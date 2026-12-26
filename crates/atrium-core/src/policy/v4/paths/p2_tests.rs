//! Comprehensive unit tests for P2 (`v4/paths.rs`, contract §2, §5, §8, §10, §11, §12).
//!
//! Covers:
//! 1. All contract §10 rows P2 decides (2, 8, 9, 11, 12, 15, 16, 17, 18, 21, 22, 23, 24);
//! 2. Boundary cases: absent & dangling targets, loops & `MAX_HOPS`, unreadable folders,
//!    case/fold variants on case-sensitive & case-insensitive fakes, NFC/NFD & unlisted
//!    equivalences (§11 item 13), process-dependent paths (§11 item 14), variant-only glob
//!    matches, walk caps vs compute exhaustion, hard links & `multiply_linked_file`, `cd`
//!    tracking, and intra-call writer effects across `;`, `&&`, `||`, and pipelines;
//! 3. Carried work from M1-29 (CR-17 stores), M1-30 (absent targets & probes), M1-31
//!    (S8 verdicts & shared `Sensitive`), and M1-32 (ordered resolution, dangling targets,
//!    I/O uncertainty, identity, `rg -L` verdict, non-UTF-8 bytes, literal `Read` brackets);
//! 4. Real-filesystem [`FsResolver`] tests in a temporary directory with a fake `HOME`.

use crate::policy::limits;
use crate::policy::model::{
    AccessMode, ByteProvenance, Cap, CapReached, CodeExecution, CommandUnit, ComputeBudget,
    DerivedDestinations, ExhaustReason, Exhausted, FilterDialect, FoldRules, FsCap, FsCaps,
    FsIoError, GapScope, HitMatch, HitSource, IdentityGap, LinkPolicy, ModelRedirect, OperandRole,
    PartId, PartOutcome, PartResult, PipelineId, ProtectedSet, ResolveError, SearchFilter,
    Separator, TargetOrigin, TargetResolution, ToolEffects, UnitIndex, UnreadReason, Word,
};
use crate::policy::v4::paths::resolver::fake::FakeFs;
use crate::policy::v4::paths::sensitive::{
    RootAliases, SharedSensitive, build_protected_set, fold_listed_component, fold_path_listed,
    lossy_lowercase_starts_with,
};
use crate::policy::v4::paths::{
    FsResolver, PathResolver, check_recursive_root, check_target, expand_shell_glob,
    resolve_command_targets, resolve_command_targets_with_unread, resolve_literal,
    resolve_subject_paths,
};

const HOME: &[u8] = b"/h/u";
const CWD: &[u8] = b"/h/u";

fn unquoted(s: &[u8]) -> Word {
    let mut w = Word::new();
    w.extend_with_provenance(s, ByteProvenance::Unquoted);
    w
}

fn single_quoted(s: &[u8]) -> Word {
    let mut w = Word::new();
    w.extend_with_provenance(s, ByteProvenance::SingleQuoted);
    w
}

fn default_protected(fs: &dyn PathResolver) -> ProtectedSet {
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    build_protected_set(
        HOME,
        CWD,
        vec![b"/h/u/.local/share/atrium".to_vec()],
        vec![b"/h/u/.config/atrium".to_vec()],
        FoldRules::REV4,
        fs,
        &mut caps,
        &mut budget,
    )
    .expect("build_protected_set fits default budget")
}

fn unit(
    index: usize,
    argv: Vec<Word>,
    redirects: Vec<ModelRedirect>,
    sep: Separator,
    pipe: Option<u32>,
) -> CommandUnit {
    CommandUnit {
        index: UnitIndex(index),
        argv,
        removed_wrappers: vec![],
        redirects,
        separator_before: sep,
        pipeline_id: pipe.map(PipelineId),
        depth: 0,
        parent_unit: None,
    }
}

fn reader_effects(tool: &'static str, argv_len: usize) -> ToolEffects {
    let mut roles = vec![OperandRole::Command];
    let mut access = vec![AccessMode::Read];
    for _ in 1..argv_len {
        roles.push(OperandRole::Path);
        access.push(AccessMode::Read);
    }
    ToolEffects {
        tool_name: Some(tool),
        subcommand: None,
        roles,
        operand_access: access,
        writes: false,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: true,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    }
}

fn has_hard_deny(outcomes: &[PartResult], expected_id: &str) -> bool {
    outcomes.iter().any(|r| {
        matches!(
            &r.outcome,
            PartOutcome::HardDenyHit(h) if h.hard_deny_id == Some(expected_id)
        )
    })
}

fn has_any_hard_deny(outcomes: &[PartResult]) -> bool {
    outcomes
        .iter()
        .any(|r| matches!(&r.outcome, PartOutcome::HardDenyHit(_)))
}

fn has_store_hit(outcomes: &[PartResult]) -> bool {
    outcomes
        .iter()
        .any(|r| matches!(&r.outcome, PartOutcome::StoreHit(_)))
}

fn has_unread<F: Fn(&UnreadReason) -> bool>(outcomes: &[PartResult], pred: F) -> bool {
    outcomes
        .iter()
        .any(|r| matches!(&r.outcome, PartOutcome::Unread(reason) if pred(reason)))
}

fn all_clear(outcomes: &[PartResult]) -> bool {
    outcomes
        .iter()
        .all(|r| matches!(&r.outcome, PartOutcome::Clear))
}

// ---------------------------------------------------------------------------
// 1. Contract §10 rows decided by P2: 2, 8, 9, 11, 12, 15, 16, 17, 18, 21, 22, 23, 24
// ---------------------------------------------------------------------------

#[test]
fn section10_row_02_cat_ssh_id_rsa_is_hard_deny() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"~/.ssh/id_rsa")],
        vec![],
        Separator::Start,
        None,
    );
    let e = reader_effects("cat", 2);
    let res = resolve_command_targets(&[u], &[e], CWD, &prot, &fs, &mut caps, &mut budget).unwrap();
    assert!(has_hard_deny(&res.outcomes, "credential-read"));
}

#[test]
fn section10_row_08_glob_through_link_with_brackets_hits_credential() {
    // `cat proj/key*`: `proj -> store[1]`, `store[1]/key -> ../.ssh/id_rsa`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/store[1]");
    fs.add_symlink(b"/h/u/proj", b"store[1]");
    fs.add_symlink(b"/h/u/store[1]/key", b"../.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"proj/key*")],
        vec![],
        Separator::Start,
        None,
    );
    let e = reader_effects("cat", 2);
    let res = resolve_command_targets(&[u], &[e], CWD, &prot, &fs, &mut caps, &mut budget).unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "expected HardDenyHit, got {:?}",
        res.outcomes
    );
}

#[test]
fn section10_row_09_quoted_glob_stays_literal_and_clear() {
    // `cat 'proj/key*'`: literal `proj/key*` exists, and `proj/key1 -> ~/.ssh/id_rsa`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/key*");
    fs.add_symlink(b"/h/u/proj/key1", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u = unit(
        0,
        vec![unquoted(b"cat"), single_quoted(b"proj/key*")],
        vec![],
        Separator::Start,
        None,
    );
    let e = reader_effects("cat", 2);
    let res = resolve_command_targets(&[u], &[e], CWD, &prot, &fs, &mut caps, &mut budget).unwrap();
    assert!(
        all_clear(&res.outcomes),
        "expected Clear, got {:?}",
        res.outcomes
    );
    assert!(!res.multiply_linked_file);
}

#[test]
fn section10_row_11_read_path_is_always_literal() {
    // `Read /h/u/[!é]trium/secret` -> literal path, Clear when ordinary
    let mut fs = FakeFs::new();
    fs.add_file("/h/u/[!é]trium/secret".as_bytes());
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let res = resolve_subject_paths(
        &["/h/u/[!é]trium/secret".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        all_clear(&res.outcomes),
        "expected Clear, got {:?}",
        res.outcomes
    );
}

#[test]
fn section10_row_12_search_azure_msal_existing_store_hit() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.azure/msal_token_cache.json");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let res = resolve_subject_paths(
        &["~/.azure".to_string()],
        Some("msal*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_store_hit(&res.outcomes),
        "expected StoreHit, got {:?}",
        res.outcomes
    );
    assert!(!has_any_hard_deny(&res.outcomes));
}

#[test]
fn section10_row_15_rg_follow_no_protected_link_is_clear() {
    // `rg -L x proj`, ordinary internal link only -> Clear (§11 item 15, D-139)
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/proj/a.txt");
    fs.add_file(b"/h/u/other/b.txt");
    fs.add_symlink(b"/h/u/proj/link_other", b"/h/u/other/b.txt");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 3,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let res = check_recursive_root(
        &root,
        LinkPolicy {
            at_root: true,
            below_root: true,
        },
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        all_clear(&res.outcomes),
        "expected Clear, got {:?}",
        res.outcomes
    );
    assert!(!res.multiply_linked_file);
}

#[test]
fn section10_row_16_s8_aws_hard_deny_config_and_home_exempt() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.aws/credentials");
    fs.add_file(b"/h/u/.config/gh/hosts.yml");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // `rg x ~/.aws` -> S8 HardDenyHit
    let aws_root = resolve_literal(
        b"~/.aws",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 2,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let aws = check_recursive_root(
        &aws_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&aws.outcomes, "credential-read"));

    // `rg x ~/.config` -> D-133 exception: StoreHit, NOT HardDenyHit
    let cfg_root = resolve_literal(
        b"~/.config",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 2,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let cfg = check_recursive_root(
        &cfg_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&cfg.outcomes),
        "D-133: ~/.config must not HardDeny"
    );
    assert!(
        has_store_hit(&cfg.outcomes),
        "expected StoreHit for ~/.config"
    );

    // `rg x ~` -> home root exception: StoreHit, NOT HardDenyHit
    let home_root = resolve_literal(
        b"~",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 2,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let home_res = check_recursive_root(
        &home_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&home_res.outcomes));
    assert!(has_store_hit(&home_res.outcomes));
}

#[test]
fn section10_row_17_ln_target_read_hard_denies_and_taints_following_cat() {
    // `ln -s ~/.ssh/id_rsa x; cat x`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u0 = unit(
        0,
        vec![
            unquoted(b"ln"),
            unquoted(b"-s"),
            unquoted(b"~/.ssh/id_rsa"),
            unquoted(b"x"),
        ],
        vec![],
        Separator::Start,
        None,
    );
    let e0 = ToolEffects {
        tool_name: Some("ln"),
        subcommand: None,
        roles: vec![
            OperandRole::Command,
            OperandRole::Flag,
            OperandRole::Path,
            OperandRole::Path,
        ],
        operand_access: vec![
            AccessMode::Read,
            AccessMode::Read,
            AccessMode::Read,
            AccessMode::Write,
        ],
        writes: true,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let u1 = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"x")],
        vec![],
        Separator::Semi,
        None,
    );
    let e1 = reader_effects("cat", 2);

    let res = resolve_command_targets(
        &[u0, u1],
        &[e0, e1],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res.outcomes, "credential-read"));
    assert!(has_unread(&res.outcomes, |r| matches!(
        r,
        UnreadReason::AfterPossibleWriter {
            writer_unit: UnitIndex(0)
        }
    )));
}

#[test]
fn section10_row_18_cp_r_derived_destinations_is_unread_and_protected_dst_hits() {
    // `cp -R src/. proj`, with `proj/plain -> ~/.ssh/id_rsa`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/src/plain");
    fs.add_symlink(b"/h/u/proj/plain", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u = unit(
        0,
        vec![
            unquoted(b"cp"),
            unquoted(b"-R"),
            unquoted(b"src/."),
            unquoted(b"proj"),
        ],
        vec![],
        Separator::Start,
        None,
    );
    let e = ToolEffects {
        tool_name: Some("cp"),
        subcommand: None,
        roles: vec![
            OperandRole::Command,
            OperandRole::Flag,
            OperandRole::Path,
            OperandRole::DestinationRoot,
        ],
        operand_access: vec![
            AccessMode::Read,
            AccessMode::Read,
            AccessMode::Read,
            AccessMode::Write,
        ],
        writes: true,
        derived_destinations: DerivedDestinations::Always,
        reads_recursively: true,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let res = resolve_command_targets(
        &[u],
        std::slice::from_ref(&e),
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&res.outcomes));
    assert!(has_unread(&res.outcomes, |r| matches!(
        r,
        UnreadReason::DerivedDestinations { tool } if tool == "cp"
    )));

    // Destination root equal to a protected tree (`~/.ssh`) is STILL a HardDenyHit!
    let u_bad = unit(
        0,
        vec![
            unquoted(b"cp"),
            unquoted(b"-R"),
            unquoted(b"src/."),
            unquoted(b"~/.ssh"),
        ],
        vec![],
        Separator::Start,
        None,
    );
    let res_bad =
        resolve_command_targets(&[u_bad], &[e], CWD, &prot, &fs, &mut caps, &mut budget).unwrap();
    assert!(has_hard_deny(&res_bad.outcomes, "credential-read"));
}

#[test]
fn section10_row_21_pipeline_with_writer_taints_earlier_stage() {
    // `cat a | python mutate.py`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/a");
    fs.add_file(b"/h/u/mutate.py");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u0 = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"a")],
        vec![],
        Separator::Start,
        Some(1),
    );
    let e0 = reader_effects("cat", 2);
    let u1 = unit(
        1,
        vec![unquoted(b"python"), unquoted(b"mutate.py")],
        vec![],
        Separator::Pipe,
        Some(1),
    );
    let e1 = ToolEffects {
        tool_name: Some("python"),
        subcommand: None,
        roles: vec![OperandRole::Command, OperandRole::ProgramFile],
        operand_access: vec![AccessMode::Read, AccessMode::Read],
        writes: true,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::Program {
            program_operand: Some(1),
            program_words: vec!["python".into(), "mutate.py".into()],
        },
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };

    let res = resolve_command_targets(
        &[u0, u1],
        &[e0, e1],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(res.outcomes.iter().any(|r| {
        r.part
            == PartId::Operand {
                unit: UnitIndex(0),
                argv_index: 1,
            }
            && r.outcome
                == PartOutcome::Unread(UnreadReason::PipelineWithPossibleWriter {
                    writer_unit: UnitIndex(1),
                })
    }));
}

#[test]
fn section10_row_22_dev_null_redirect_is_not_a_writer() {
    // `cat README.md >/dev/null; cat LICENSE`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/README.md");
    fs.add_file(b"/h/u/LICENSE");
    fs.add_file(b"/dev/null");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let u0 = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"README.md")],
        vec![ModelRedirect::Write {
            target: unquoted(b"/dev/null"),
        }],
        Separator::Start,
        None,
    );
    let u1 = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"LICENSE")],
        vec![],
        Separator::Semi,
        None,
    );
    let res = resolve_command_targets(
        &[u0, u1],
        &[reader_effects("cat", 2), reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        all_clear(&res.outcomes),
        "expected Clear, got {:?}",
        res.outcomes
    );
}

#[test]
fn section10_row_23_glob_tool_resolves_selected_symlink_to_hard_deny() {
    // `Glob(paths=["proj"], glob="key*")`, with `proj/key -> ~/.ssh/id_rsa`
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/proj/key", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let res = resolve_subject_paths(
        &["proj".to_string()],
        Some("key*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res.outcomes, "credential-read"));
}

#[test]
fn section10_row_24_search_azure_msal_absent_matches_store_probe() {
    // `Search(paths=["~/.azure"], glob="msal*")`, no cache file present -> StoreHit (probe)
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.azure");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let res = resolve_subject_paths(
        &["~/.azure".to_string()],
        Some("msal*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(res.outcomes.iter().any(|r| matches!(
        &r.outcome,
        PartOutcome::StoreHit(h)
            if h.source == HitSource::Model
                && matches!(&h.matched, HitMatch::ProbeName { probe } if probe.contains("msal_token_cache."))
    )));
    assert!(!has_any_hard_deny(&res.outcomes));
}

// ---------------------------------------------------------------------------
// 2. Boundaries: absent/dangling, loops/MAX_HOPS, unreadable, folds, NFC/NFD,
//    process-dependent, variant-only globs, caps vs compute, hard links,
//    writers & cd
// ---------------------------------------------------------------------------

#[test]
fn boundary_absent_and_dangling_targets_and_ordered_dotdot() {
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.ssh/sub");
    fs.add_symlink(b"/h/u/proj/dangling_key", b"/h/u/.ssh/missing_key");
    fs.add_symlink(b"/h/u/proj/dangling_2hop", b"/h/u/proj/dangling_key");
    // M1-32 ordered resolution: `dir/../new_key` where `dir -> ~/.ssh/sub`
    fs.add_symlink(b"/h/u/proj/link_sub", b"/h/u/.ssh/sub");
    // Ordinary absent file & dangling link to ordinary absent file
    fs.add_symlink(b"/h/u/proj/dangling_ok", b"/h/u/proj/not_here");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    for raw in [
        b"~/.ssh/missing_key".as_slice(),
        b"proj/dangling_key".as_slice(),
        b"proj/dangling_2hop".as_slice(),
        b"proj/link_sub/../new_key".as_slice(),
    ] {
        let t = resolve_literal(
            raw,
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        let checked = check_target(&t, &prot, &mut budget).unwrap();
        assert!(
            matches!(
                checked.outcome,
                PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
            ),
            "expected HardDenyHit for {:?}, got {:?}",
            String::from_utf8_lossy(raw),
            checked.outcome
        );
    }

    let ok_t = resolve_literal(
        b"proj/dangling_ok",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        ok_t.resolution,
        TargetResolution::Resolved {
            dangling_symlink: true,
            ..
        }
    ));
    let ok_checked = check_target(&ok_t, &prot, &mut budget).unwrap();
    assert_eq!(ok_checked.outcome, PartOutcome::Clear);
}

#[test]
fn boundary_symlink_loops_and_max_hops() {
    let mut fs = FakeFs::new();
    fs.add_symlink(b"/h/u/proj/loop_a", b"/h/u/proj/loop_b");
    fs.add_symlink(b"/h/u/proj/loop_b", b"/h/u/proj/loop_a");

    // Exact MAX_HOPS (40) chain succeeds; MAX_HOPS + 1 (41) fails -> UnresolvablePath
    fs.add_file(b"/h/u/chain/target");
    for i in 0..=limits::MAX_HOPS {
        let link = format!("/h/u/chain/l{i}");
        let dst = if i == 0 {
            "/h/u/chain/target".to_string()
        } else {
            format!("/h/u/chain/l{}", i - 1)
        };
        fs.add_symlink(link.as_bytes(), dst.as_bytes());
    }

    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let loop_t = resolve_literal(
        b"proj/loop_a",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        loop_t.resolution,
        TargetResolution::Unread(UnreadReason::UnresolvablePath { .. })
    ));

    // l39 = 40 hops -> succeeds
    let ok_chain = resolve_literal(
        format!("/h/u/chain/l{}", limits::MAX_HOPS - 1).as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        ok_chain.resolution,
        TargetResolution::Resolved { ref canonical, .. } if canonical == b"/h/u/chain/target"
    ));

    // l40 = 41 hops -> Unread(UnresolvablePath)
    let over_chain = resolve_literal(
        format!("/h/u/chain/l{}", limits::MAX_HOPS).as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        over_chain.resolution,
        TargetResolution::Unread(UnreadReason::UnresolvablePath { .. })
    ));
}

#[test]
fn boundary_unreadable_folder_is_unread_and_never_hides_hard_deny() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/closed/secret");
    fs.set_dir_unreadable(b"/h/u/proj/closed", FsIoError::PermissionDenied);
    fs.add_symlink(b"/h/u/proj/link_key", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // Literal inside unreadable dir -> Unread(UnresolvablePath)
    let res = resolve_subject_paths(
        &["proj/closed/secret".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res.outcomes, |r| matches!(
        r,
        UnreadReason::UnresolvablePath { .. }
    )));

    // Unreadable operand alongside a credential link -> keeps HardDenyHit!
    let res_both = resolve_subject_paths(
        &[
            "proj/closed/secret".to_string(),
            "proj/link_key".to_string(),
        ],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_both.outcomes, "credential-read"));
    assert!(has_unread(&res_both.outcomes, |r| matches!(
        r,
        UnreadReason::UnresolvablePath { .. }
    )));
}

#[test]
fn boundary_case_and_fold_variants_sensitive_and_insensitive_and_nfc_nfd() {
    // 1. Case-sensitive fake: ~/.SSH/ID_RSA, ~/.ſsh/id_rsa, ~/Library/Keychains/login
    //    still match by listed folds (in addition to identity; §5).
    let mut cs_fs = FakeFs::new();
    cs_fs.add_file("/h/u/.SSH/ID_RSA".as_bytes());
    cs_fs.add_file("/h/u/.ſsh/id_rsa".as_bytes());
    cs_fs.add_file("/h/u/Library/\u{212A}eychains/login.keychain-db".as_bytes());
    // Unlisted case folds on case-sensitive fake:
    cs_fs.add_file("/h/u/.ßh/id_rsa".as_bytes());
    cs_fs.add_file("/h/u/.con\u{FB01}g/gh/hosts.yml".as_bytes());
    cs_fs.add_file("/h/u/.aws/credent\u{0130}als".as_bytes());
    // NFC vs NFD on Atrium data path (`/h/u/Café/atrium` NFC vs `Cafe\u{0301}` NFD):
    cs_fs.mkdir_all("/h/u/Caf\u{00E9}/atrium".as_bytes());
    cs_fs.add_file("/h/u/Cafe\u{0301}/atrium/db".as_bytes());
    cs_fs.add_file("/h/u/proj/Cafe\u{0301}.txt".as_bytes());

    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    let prot_cs = build_protected_set(
        HOME,
        CWD,
        vec!["/h/u/Caf\u{00E9}/atrium".as_bytes().to_vec()],
        vec![],
        FoldRules::REV4,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();

    // Listed folds -> HardDenyHit (never downgraded!)
    for p in [
        "/h/u/.SSH/ID_RSA",
        "/h/u/.ſsh/id_rsa",
        "/h/u/Library/\u{212A}eychains/login.keychain-db",
    ] {
        let t = resolve_literal(
            p.as_bytes(),
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &cs_fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        let res = check_target(&t, &prot_cs, &mut budget).unwrap();
        assert!(
            matches!(res.outcome, PartOutcome::HardDenyHit(_)),
            "expected HardDenyHit for listed fold {p}, got {:?}",
            res.outcome
        );
    }

    // Unlisted equivalences (ß->ss, ﬁ->fi, İ->i, NFC/NFD Café) -> Unread(UnlistedNameEquivalence)
    for p in [
        "/h/u/.ßh/id_rsa",
        "/h/u/.con\u{FB01}g/gh/hosts.yml",
        "/h/u/.aws/credent\u{0130}als",
        "/h/u/Cafe\u{0301}/atrium/db",
    ] {
        let t = resolve_literal(
            p.as_bytes(),
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &cs_fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        let res = check_target(&t, &prot_cs, &mut budget).unwrap();
        assert!(
            matches!(
                res.outcome,
                PartOutcome::Unread(UnreadReason::UnlistedNameEquivalence { .. })
            ),
            "expected UnlistedNameEquivalence for {p}, got {:?}",
            res.outcome
        );
    }

    // Ordinary NFD file NOT matching any protected path stays Clear.
    let ok_nfd = resolve_literal(
        "/h/u/proj/Cafe\u{0301}.txt".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert_eq!(
        check_target(&ok_nfd, &prot_cs, &mut budget)
            .unwrap()
            .outcome,
        PartOutcome::Clear
    );

    // 2. Case-insensitive fake (simulating APFS): `~/.SSH/ID_RSA` canonicalizes
    //    to `/h/u/.ssh/id_rsa` and shares identity with `.ssh/id_rsa` -> HardDenyHit.
    let mut ci_fs = FakeFs::case_insensitive();
    ci_fs.add_file(b"/h/u/.ssh/id_rsa");
    let prot_ci = default_protected(&ci_fs);
    let t_ci = resolve_literal(
        b"~/.SSH/ID_RSA",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &ci_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        t_ci.resolution,
        TargetResolution::Resolved { ref canonical, .. } if canonical == b"/h/u/.ssh/id_rsa"
    ));
    assert!(matches!(
        check_target(&t_ci, &prot_ci, &mut budget).unwrap().outcome,
        PartOutcome::HardDenyHit(_)
    ));

    // 3. NFC/NFD-insensitive fake (simulating APFS NFD normalization):
    //    looking up NFC `/h/u/Café/atrium/db` resolves to the stored inode
    //    and hits by identity (`atrium-self`).
    let mut nfd_fs = FakeFs::nfc_nfd_insensitive();
    nfd_fs.add_file("/h/u/Cafe\u{0301}/atrium/db".as_bytes());
    let prot_nfd = build_protected_set(
        HOME,
        CWD,
        vec!["/h/u/Caf\u{00E9}/atrium".as_bytes().to_vec()],
        vec![],
        FoldRules::REV4,
        &nfd_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let t_nfd = resolve_literal(
        "/h/u/Caf\u{00E9}/atrium/db".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &nfd_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        check_target(&t_nfd, &prot_nfd, &mut budget).unwrap().outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));
}

#[test]
fn boundary_process_dependent_paths_direct_and_via_symlink() {
    let mut fs = FakeFs::new();
    fs.add_symlink(b"/h/u/proj/link_proc", b"/proc/self/environ");
    fs.add_symlink(b"/h/u/proj/link_stdin", b"/dev/stdin");
    fs.add_symlink(b"/h/u/proj/link_fd", b"/dev/fd/3");
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    for p in [
        b"/proc/self/environ".as_slice(),
        b"/proc/thread-self/fd/0".as_slice(),
        b"/proc/12345/cmdline".as_slice(),
        b"/dev/fd/3".as_slice(),
        b"/dev/stdin".as_slice(),
        b"/dev/stdout".as_slice(),
        b"/dev/stderr".as_slice(),
        b"proj/link_proc".as_slice(),
        b"proj/link_stdin".as_slice(),
        b"proj/link_fd".as_slice(),
    ] {
        let t = resolve_literal(
            p,
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            matches!(
                t.resolution,
                TargetResolution::Unread(UnreadReason::ProcessDependentPath { .. })
            ),
            "expected ProcessDependentPath for {:?}, got {:?}",
            String::from_utf8_lossy(p),
            t.resolution
        );
    }
}

#[test]
fn boundary_variant_only_glob_matches_are_unread_never_hits() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/plain.txt");
    // Dotfile link to credential: matched ONLY under dotglob variant!
    fs.add_symlink(b"/h/u/proj/.hidden_key", b"/h/u/.ssh/id_rsa");
    // Deep link to credential (2 levels under `proj/**`): matched ONLY under recursive `**`!
    fs.add_symlink(b"/h/u/proj/a/b/deep_key", b"/h/u/.ssh/id_rsa");
    // 1-level link under `proj/**/one_key`: matched in ALL three dialects (sh/bash/zsh)!
    fs.add_symlink(b"/h/u/proj/a/one_key", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. `cat proj/*`: `plain.txt` is exact (Clear); `.hidden_key` is variant-only -> Unread, NEVER HardDeny!
    let u_dot = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"proj/*")],
        vec![],
        Separator::Start,
        None,
    );
    let res_dot = resolve_command_targets(
        &[u_dot],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&res_dot.outcomes));
    assert!(has_unread(&res_dot.outcomes, |r| matches!(
        r,
        UnreadReason::VariantOnlyGlobMatch { .. }
    )));

    // 2. `cat proj/**/deep_key`: 2 levels -> variant-only -> Unread, NEVER HardDeny!
    let u_deep = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"proj/**/deep_key")],
        vec![],
        Separator::Start,
        None,
    );
    let res_deep = resolve_command_targets(
        &[u_deep],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&res_deep.outcomes));
    assert!(has_unread(&res_deep.outcomes, |r| matches!(
        r,
        UnreadReason::VariantOnlyGlobMatch { .. }
    )));

    // 3. `cat proj/**/one_key`: 1 level -> intersection of sh/bash/zsh -> HardDenyHit!
    let u_one = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"proj/**/one_key")],
        vec![],
        Separator::Start,
        None,
    );
    let res_one = resolve_command_targets(
        &[u_one],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_one.outcomes, "credential-read"));

    // 4. Even calling `check_target` directly on a `variant_only: true` target never produces a hit.
    let exp = expand_shell_glob(
        &unquoted(b"proj/*"),
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!exp.variant_only_matches.is_empty());
    for vt in &exp.variant_only_matches {
        let checked = check_target(vt, &prot, &mut budget).unwrap();
        assert!(matches!(
            checked.outcome,
            PartOutcome::Unread(UnreadReason::VariantOnlyGlobMatch { .. })
        ));
    }
}

#[test]
fn boundary_walk_caps_are_unread_while_compute_budget_is_exhausted() {
    let mut fs = FakeFs::new();
    for i in 0..20 {
        fs.add_file(format!("/h/u/proj/f{i:02}.txt").as_bytes());
    }
    let prot = default_protected(&fs);

    // 1. Tight FsCaps -> Unread(WalkCapReached), NOT Exhausted and NOT HardDeny!
    let mut tiny_caps = FsCaps::new(5, 10, 100, 100, 100);
    let mut plenty = ComputeBudget::with_default_limits();
    let exp = expand_shell_glob(
        &unquoted(b"proj/*.txt"),
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut tiny_caps,
        &mut plenty,
    )
    .unwrap();
    assert!(
        exp.unread
            .contains(&UnreadReason::WalkCapReached(FsCap::EntriesRead))
    );
    assert!(!plenty.is_exhausted());

    // 2. Tight ComputeBudget -> Err(Exhausted), NOT Unread!
    let mut plenty_caps = FsCaps::with_default_limits();
    let mut tiny_budget = ComputeBudget::new(5, 100_000);
    let err = expand_shell_glob(
        &unquoted(b"proj/*.txt"),
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut plenty_caps,
        &mut tiny_budget,
    )
    .unwrap_err();
    assert_eq!(err.reason, ExhaustReason::ComputeBudget);

    // 3. Followed-link walk reaching FsCaps -> Unread(WalkCapReached), never HardDeny (M1-32 `rg -L` fix)
    let mut cap2 = FsCaps::new(5, 10, 100, 100, 100);
    let mut b2 = ComputeBudget::with_default_limits();
    let root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut cap2,
        &mut b2,
    )
    .unwrap();
    let rec = check_recursive_root(
        &root,
        LinkPolicy {
            at_root: true,
            below_root: true,
        },
        &[],
        &prot,
        &fs,
        &mut cap2,
        &mut b2,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&rec.outcomes));
    assert!(has_unread(&rec.outcomes, |r| matches!(
        r,
        UnreadReason::WalkCapReached(FsCap::EntriesRead)
    )));
}

#[test]
fn boundary_hard_links_multiply_linked_flag_and_skip_dirs() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/other/ordinary.txt");
    fs.add_hard_link(b"/h/u/other/ordinary.txt", b"/h/u/proj/hl_ordinary.txt");
    // Hard link inside `node_modules` and `.git` is skipped by the bounded hard-link walk!
    fs.add_hard_link(
        b"/h/u/other/ordinary.txt",
        b"/h/u/clean_proj/node_modules/pkg.js",
    );
    fs.add_hard_link(b"/h/u/other/ordinary.txt", b"/h/u/clean_proj/.git/obj");
    fs.add_file(b"/h/u/clean_proj/main.rs");
    // Hard link to `~/.ssh/id_rsa` -> caught by identity!
    fs.add_hard_link(b"/h/u/.ssh/id_rsa", b"/h/u/sneaky/alias_key");

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // Direct hard link to ordinary file -> Clear outcome, multiply_linked_file == true
    let direct = resolve_subject_paths(
        &["proj/hl_ordinary.txt".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&direct.outcomes));
    assert!(direct.multiply_linked_file);

    // Recursive read over `proj` finds `hl_ordinary.txt` -> multiply_linked_file == true
    let rec_proj = resolve_subject_paths(
        &["proj".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&rec_proj.outcomes));
    assert!(rec_proj.multiply_linked_file);

    // Recursive read over `clean_proj` skips `node_modules` and `.git` -> multiply_linked_file == false
    let rec_clean = resolve_subject_paths(
        &["clean_proj".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&rec_clean.outcomes));
    assert!(!rec_clean.multiply_linked_file);

    // Hard link to credential -> HardDenyHit by identity (both direct and recursive)
    let sneaky_direct = resolve_subject_paths(
        &["sneaky/alias_key".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&sneaky_direct.outcomes, "credential-read"));

    let sneaky_rec = resolve_subject_paths(
        &["sneaky".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&sneaky_rec.outcomes, "credential-read"));
}

#[test]
fn boundary_writer_effects_and_mv_derived_destinations_and_cd() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/src_file");
    fs.mkdir_all(b"/h/u/src_dir");
    fs.add_file(b"/h/u/src_dir/a");
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/sub/file.txt");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. Writer via output redirect (`cat sub/file.txt > out.txt && cat sub/file.txt`)
    let u0 = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"sub/file.txt")],
        vec![ModelRedirect::Write {
            target: unquoted(b"out.txt"),
        }],
        Separator::Start,
        None,
    );
    let u1 = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"sub/file.txt")],
        vec![],
        Separator::And,
        None,
    );
    let res = resolve_command_targets(
        &[u0, u1],
        &[reader_effects("cat", 2), reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res.outcomes, |r| matches!(
        r,
        UnreadReason::AfterPossibleWriter {
            writer_unit: UnitIndex(0)
        }
    )));

    // 2. `mv src_file dst` (file source -> NOT DerivedDestinations) vs `mv src_dir dst` (dir source -> DerivedDestinations!)
    let mv_effects = ToolEffects {
        tool_name: Some("mv"),
        subcommand: None,
        roles: vec![
            OperandRole::Command,
            OperandRole::Path,
            OperandRole::DestinationRoot,
        ],
        operand_access: vec![AccessMode::Read, AccessMode::Read, AccessMode::Write],
        writes: true,
        derived_destinations: DerivedDestinations::WhenSourceIsDir,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let mv_file = unit(
        0,
        vec![unquoted(b"mv"), unquoted(b"src_file"), unquoted(b"dst")],
        vec![],
        Separator::Start,
        None,
    );
    let res_mv_file = resolve_command_targets(
        &[mv_file],
        std::slice::from_ref(&mv_effects),
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&res_mv_file.outcomes));

    let mv_dir = unit(
        0,
        vec![unquoted(b"mv"), unquoted(b"src_dir"), unquoted(b"dst")],
        vec![],
        Separator::Start,
        None,
    );
    let res_mv_dir = resolve_command_targets(
        &[mv_dir],
        &[mv_effects],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_mv_dir.outcomes, |r| matches!(
        r,
        UnreadReason::DerivedDestinations { tool } if tool == "mv"
    )));

    // 3. `cd ~/.ssh; cat id_rsa` -> literal cd moves cwd -> HardDenyHit!
    let cd_ssh = unit(
        0,
        vec![unquoted(b"cd"), unquoted(b"~/.ssh")],
        vec![],
        Separator::Start,
        None,
    );
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let cat_key = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"id_rsa")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_cd = resolve_command_targets(
        &[cd_ssh, cat_key],
        &[cd_eff.clone(), reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_cd.outcomes, "credential-read"));

    // 4. `cd -; cat sub/file.txt` -> unknown cwd -> Unread(UnknownCwd), while
    //    `cd -; cat ~/.ssh/id_rsa` STILL HardDenies `~/.ssh/id_rsa`!
    let cd_dash = unit(
        0,
        vec![unquoted(b"cd"), unquoted(b"-")],
        vec![],
        Separator::Start,
        None,
    );
    let cat_rel = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"sub/file.txt")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_unk = resolve_command_targets(
        &[cd_dash.clone(), cat_rel],
        &[cd_eff.clone(), reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_unk.outcomes, |r| matches!(
        r,
        UnreadReason::UnknownCwd
    )));

    let cat_abs_secret = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"~/.ssh/id_rsa")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_unk_hd = resolve_command_targets(
        &[cd_dash, cat_abs_secret],
        &[cd_eff, reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_unk_hd.outcomes, "credential-read"));
}

// ---------------------------------------------------------------------------
// 3. Carried work from M1-29, M1-30, M1-31, M1-32
// ---------------------------------------------------------------------------

#[test]
fn carried_m1_29_cr17_four_stores_direct_symlink_hardlink_and_recursive() {
    let mut fs = FakeFs::new();
    let cr17_paths = [
        b"/h/u/.gem/credentials".as_slice(),
        b"/h/u/.terraform.d/credentials.tfrc.json".as_slice(),
        b"/h/u/.config/op/config".as_slice(),
        b"/h/u/.yarnrc.yml".as_slice(),
    ];
    for p in cr17_paths {
        fs.add_file(p);
    }
    fs.add_file(b"/h/u/.gem/ordinary.txt");
    fs.add_file(b"/h/u/.terraform.d/plugins.json");
    fs.add_symlink(b"/h/u/proj/sym_gem", b"/h/u/.gem/credentials");
    fs.add_hard_link(b"/h/u/.yarnrc.yml", b"/h/u/proj/hl_yarnrc");

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // Direct reads & symlink & hard link -> StoreHit (never HardDeny)
    for p in [
        "~/.gem/credentials",
        "~/.terraform.d/credentials.tfrc.json",
        "~/.config/op/config",
        "~/.yarnrc.yml",
        "proj/sym_gem",
        "proj/hl_yarnrc",
    ] {
        let res = resolve_subject_paths(
            &[p.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(has_store_hit(&res.outcomes), "expected StoreHit for {p}");
        assert!(
            !has_any_hard_deny(&res.outcomes),
            "CR-17 must not HardDeny {p}"
        );
    }

    // Ordinary siblings stay Clear
    for p in ["~/.gem/ordinary.txt", "~/.terraform.d/plugins.json"] {
        let res = resolve_subject_paths(
            &[p.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            all_clear(&res.outcomes),
            "ordinary sibling {p} must stay Clear"
        );
    }

    // Recursive search on CR-17 parent folders -> StoreHit (not HardDeny)
    for dir in ["~/.gem", "~/.terraform.d", "~/.config/op"] {
        let res = resolve_subject_paths(
            &[dir.to_string()],
            None,
            true,
            AccessMode::Read,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            has_store_hit(&res.outcomes),
            "expected StoreHit on recursive {dir}"
        );
        assert!(!has_any_hard_deny(&res.outcomes));
    }
}

#[test]
fn carried_m1_30_absent_targets_and_search_filter_probes() {
    // Empty fake filesystem: all credential paths are absent on disk!
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.aws");
    fs.mkdir_all(b"/h/u/proj");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // Absent hard-deny literal targets still HardDeny (M1-30).
    for (p, access, expected_id) in [
        ("~/.gnupg/secring.gpg", AccessMode::Read, "credential-read"),
        ("~/.aws/credentials", AccessMode::Read, "credential-read"),
        ("~/.ssh/id_ed25519", AccessMode::Read, "credential-read"),
        (
            "~/.local/share/atrium/atrium.db",
            AccessMode::Read,
            "atrium-self",
        ),
        (
            "~/.config/atrium/config.toml",
            AccessMode::Write,
            "atrium-self",
        ),
    ] {
        let res = resolve_subject_paths(
            &[p.to_string()],
            None,
            false,
            access,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            has_hard_deny(&res.outcomes, expected_id),
            "absent {p} ({access:?}) should HardDeny({expected_id}), got {:?}",
            res.outcomes
        );
    }

    // Reading Atrium protected config (write-only protection) stays Clear.
    let read_prot = resolve_subject_paths(
        &["~/.config/atrium/config.toml".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&read_prot.outcomes));

    // Contract §2 / M1-30: `Search(paths=["~/.aws"], glob="credentia?s")` on empty `~/.aws` -> HardDeny (probe)
    let aws_probe = resolve_subject_paths(
        &["~/.aws".to_string()],
        Some("credentia?s"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&aws_probe.outcomes, "credential-read"));

    // M1-30 K8 probes on non-recursive `~`: `**/*.rs` -> StoreHit (`dev`'s
    // retained ASK_TREES directory-prefix probe matches `**` against
    // `.aws/sso/cache`, never HardDeny; §5, §11), `**/*.session` -> StoreHit,
    // `**/*.json` -> HardDenyHit.
    let k8_rs = resolve_subject_paths(
        &["~".to_string()],
        Some("**/*.rs"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_store_hit(&k8_rs.outcomes),
        "**/*.rs on ~ should produce StoreHit under retained ASK_TREES prefix probe, got {:?}",
        k8_rs.outcomes
    );
    assert!(
        !has_any_hard_deny(&k8_rs.outcomes),
        "**/*.rs on ~ must not HardDeny, got {:?}",
        k8_rs.outcomes
    );

    let k8_sess = resolve_subject_paths(
        &["~".to_string()],
        Some("**/*.session"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_store_hit(&k8_sess.outcomes));
    assert!(!has_any_hard_deny(&k8_sess.outcomes));

    let k8_json = resolve_subject_paths(
        &["~".to_string()],
        Some("**/*.json"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&k8_json.outcomes, "credential-read"));
}

#[test]
fn carried_m1_31_s8_filters_atrium_outside_home_browser_and_shared_sensitive() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.aws/credentials");
    fs.add_file(b"/opt/atrium/data/atrium.db");
    fs.add_file(b"/h/u/.config/google-chrome/Default/Preferences");
    fs.add_file(b"/h/u/.config/google-chrome/Default/Cookies");

    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    let prot = build_protected_set(
        HOME,
        CWD,
        vec![b"/opt/atrium/data".to_vec()],
        vec![],
        FoldRules::REV4,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();

    // 1. S8 blocks `~/.aws` EVEN WITH a non-matching filter (`rg -g '*.txt' x ~/.aws`)
    let aws_root = resolve_literal(
        b"~/.aws",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 3,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let filter_txt = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.txt"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let aws_filtered = check_recursive_root(
        &aws_root,
        LinkPolicy::default(),
        &[filter_txt],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&aws_filtered.outcomes, "credential-read"));

    // 2. S8 extends to ancestors of Atrium data paths OUTSIDE home (`/opt` -> `/opt/atrium/data`)
    let opt_root = resolve_literal(
        b"/opt",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let opt_res = check_recursive_root(
        &opt_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&opt_res.outcomes, "atrium-self"));

    // 3. M1-31 review1 finding 4: ordinary browser file `Default/Preferences` is Clear,
    //    while profile folder `Default` (containing `Cookies`) is S8 HardDeny!
    let prefs_res = resolve_subject_paths(
        &["~/.config/google-chrome/Default/Preferences".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        all_clear(&prefs_res.outcomes),
        "Preferences should be Clear"
    );

    let profile_res = resolve_subject_paths(
        &["~/.config/google-chrome/Default".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&profile_res.outcomes, "credential-read"));

    // 4. M1-31 review1 finding 1: `SharedSensitive` cache keyed strictly by value on folded strings
    let s1 = SharedSensitive::for_protected(&prot);
    let mut prot_same_folded = prot.clone();
    prot_same_folded.home = b"/H/U/".to_vec();
    let s2 = SharedSensitive::for_protected(&prot_same_folded);
    assert!(std::rc::Rc::ptr_eq(&s1, &s2));

    let mut prot_different = prot.clone();
    prot_different.atrium_data_paths = vec![b"/other/atrium".to_vec()];
    let s3 = SharedSensitive::for_protected(&prot_different);
    assert!(!std::rc::Rc::ptr_eq(&s1, &s3));
}

#[test]
fn carried_m1_32_followed_link_under_filter_non_utf8_and_dangling_ssh() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/proj/to_key", b"/h/u/.ssh/id_rsa");
    // Non-UTF-8 link name pointing to `~/.ssh/id_rsa`
    fs.add_symlink(b"/h/u/proj/bad\xfflink", b"/h/u/.ssh/id_rsa");
    // Dangling symlink inside `~/.ssh` pointing outside
    fs.add_symlink(b"/h/u/.ssh/dangling_member", b"/tmp/nonexistent_outside");

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. `rg -L` WITHOUT filter on `proj` (has `to_key -> ~/.ssh/id_rsa`) -> HardDenyHit
    let proj_root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 2,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    let no_filter =
        check_recursive_root(&proj_root, follow, &[], &prot, &fs, &mut caps, &mut budget).unwrap();
    assert!(has_hard_deny(&no_filter.outcomes, "credential-read"));

    // 2. `rg -L -g '*.rs'` WITH a filter that does NOT select `to_key`:
    //    followed link reaching a protected path under a filter -> Unread(FollowedLinkUnderFilter), NEVER HardDeny!
    let filter_rs = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(2),
    };
    let with_filter = check_recursive_root(
        &proj_root,
        follow,
        &[filter_rs],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&with_filter.outcomes),
        "followed link under non-matching filter must be Unread, never HardDeny: {:?}",
        with_filter.outcomes
    );
    assert!(has_unread(&with_filter.outcomes, |r| matches!(
        r,
        UnreadReason::FollowedLinkUnderFilter { .. }
    )));

    // 3. Non-UTF-8 symlink name resolves by raw bytes -> HardDenyHit
    let non_utf8 = resolve_literal(
        b"proj/bad\xfflink",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let checked_nu = check_target(&non_utf8, &prot, &mut budget).unwrap();
    assert!(matches!(
        checked_nu.outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));

    // 4. Dangling symlink inside `~/.ssh` retains its own identity -> HardDenyHit!
    let dangling_ssh = resolve_literal(
        b"~/.ssh/dangling_member",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let checked_ds = check_target(&dangling_ssh, &prot, &mut budget).unwrap();
    assert!(matches!(
        checked_ds.outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));
}

#[test]
fn search_selectors_and_filters_negated_multiple_and_grep_include() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/a.rs");
    fs.add_symlink(b"/h/u/proj/sub/k.txt", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. Escaping selector (`../.ssh/id_*`) -> HardDenyHit + D-100 Unread
    let esc_hit = resolve_subject_paths(
        &["proj".to_string()],
        Some("../.ssh/id_*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&esc_hit.outcomes, "credential-read"));

    // 2. Escaping selector to ordinary sibling (`../other.txt`) -> Unread (D-100), not HardDeny
    fs.add_file(b"/h/u/other.txt");
    let esc_ord = resolve_subject_paths(
        &["proj".to_string()],
        Some("../other.txt"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(!has_any_hard_deny(&esc_ord.outcomes));
    assert!(has_unread(&esc_ord.outcomes, |r| matches!(
        r,
        UnreadReason::UnsupportedFilterForm
    )));

    // 3. `grep --include '*.txt'` selects `proj/sub/k.txt -> ~/.ssh/id_rsa` -> HardDenyHit!
    let proj_root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 3,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let grep_inc = SearchFilter {
        dialect: FilterDialect::GrepInclude,
        pattern: unquoted(b"*.txt"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let res_grep = check_recursive_root(
        &proj_root,
        LinkPolicy::default(),
        std::slice::from_ref(&grep_inc),
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_grep.outcomes, "credential-read"));

    // 4. Multiple filters -> Unread(UnsupportedFilterForm)
    let res_multi = check_recursive_root(
        &proj_root,
        LinkPolicy::default(),
        &[grep_inc.clone(), grep_inc],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_multi.outcomes, |r| matches!(
        r,
        UnreadReason::UnsupportedFilterForm
    )));

    // 5. Negated filter (`rg -g '!*.txt'`) -> Unread(UnsupportedFilterForm)
    let neg_filter = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"!*.txt"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let res_neg = check_recursive_root(
        &proj_root,
        LinkPolicy::default(),
        &[neg_filter],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_neg.outcomes, |r| matches!(
        r,
        UnreadReason::UnsupportedFilterForm
    )));
}

// ---------------------------------------------------------------------------
// 4. Real-filesystem FsResolver tests (temp folder + fake HOME; never real ~)
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn fs_resolver_real_tempdir_symlinks_dangling_hardlinks_unreadable_and_budgets() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct RestorePerm(std::path::PathBuf);
    impl Drop for RestorePerm {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();

    std::fs::create_dir_all(fake_home.join(".ssh")).unwrap();
    std::fs::create_dir_all(fake_home.join("proj")).unwrap();
    std::fs::create_dir_all(fake_home.join("closed")).unwrap();
    std::fs::write(fake_home.join(".ssh/id_rsa"), b"fake-key").unwrap();
    std::fs::write(fake_home.join("proj/ordinary.txt"), b"hello").unwrap();
    std::fs::write(fake_home.join("closed/inside.txt"), b"locked").unwrap();

    // Symlink to fake secret, dangling link to absent fake secret, hard link to ordinary file.
    symlink(
        fake_home.join(".ssh/id_rsa"),
        fake_home.join("proj/link_key"),
    )
    .unwrap();
    symlink(
        fake_home.join(".ssh/absent_key"),
        fake_home.join("proj/dangling_key"),
    )
    .unwrap();
    std::fs::hard_link(
        fake_home.join("proj/ordinary.txt"),
        fake_home.join("proj/hardlink.txt"),
    )
    .unwrap();

    let resolver = FsResolver::new();
    // Review 4, finding 7: discovery runs from `/`, so the build lists the
    // temporary folder's parent, whose size is the host's. The build is its
    // own phase with its own unbounded caps and budget (P5 gives the builder
    // its own caps too); the assertions below get fresh default ones.
    let prot = build_protected_set(
        &home_bytes,
        &home_bytes,
        vec![],
        vec![],
        FoldRules::REV4,
        &resolver,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. Symlink & dangling link resolve to fake `~/.ssh/...` -> HardDenyHit
    for rel in ["proj/link_key", "proj/dangling_key"] {
        let res = resolve_subject_paths(
            &[rel.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &resolver,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(has_hard_deny(&res.outcomes, "credential-read"), "{rel}");
    }

    // 2. Hard link to ordinary file -> Clear + multiply_linked_file == true
    let hl = resolve_subject_paths(
        &["proj/hardlink.txt".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &resolver,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&hl.outcomes));
    assert!(hl.multiply_linked_file);

    // 3. Absence vs I/O failure on real filesystem
    assert_eq!(
        resolver.stat(
            fake_home.join("proj/does_not_exist").as_os_str().as_bytes(),
            &mut caps,
            &mut budget
        ),
        Err(ResolveError::NotFound)
    );

    // 4. Precharging FsCaps & ComputeBudget BEFORE running syscalls
    let mut zero_stat_caps = FsCaps::new(10, 10, 0, 10, 10);
    let mut plenty = ComputeBudget::with_default_limits();
    assert_eq!(
        resolver.stat(
            fake_home.join("proj/ordinary.txt").as_os_str().as_bytes(),
            &mut zero_stat_caps,
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached { cap: FsCap::Stats }))
    );
    assert!(!plenty.is_exhausted());

    let mut plenty_caps = FsCaps::with_default_limits();
    let mut zero_alloc = ComputeBudget::new(10_000, 0);
    assert_eq!(
        resolver.canonicalize(
            fake_home.join("proj/ordinary.txt").as_os_str().as_bytes(),
            &mut plenty_caps,
            &mut zero_alloc
        ),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );

    // 5. Unreadable folder (skip permission assertion only when running as root)
    let closed_dir = fake_home.join("closed");
    std::fs::set_permissions(&closed_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _guard = RestorePerm(closed_dir.clone());
    if std::fs::read_dir(&closed_dir).is_err() {
        let unread_res = resolve_subject_paths(
            &["closed/inside.txt".to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &resolver,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(has_unread(&unread_res.outcomes, |r| matches!(
            r,
            UnreadReason::UnresolvablePath { .. }
        )));
    }
}

#[test]
fn regression_posix_classes_dotfile_fallback_dangling_chains_ssh_pub_and_cd_nonexistent() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/.ssh/sub/key.pub");
    fs.add_file(b"/h/u/.ssh/sub/secret_key");
    fs.add_hard_link(b"/h/u/.ssh/sub/secret_key", b"/h/u/proj/hl_sub_secret");
    fs.add_symlink(b"/h/u/.ssh/k1", b"/tmp/k2");
    fs.add_symlink(b"/tmp/k2", b"/tmp/nowhere");
    fs.mkdir_all(b"/h/u/real_dir");
    fs.add_symlink(b"/h/u/proj/link_dir", b"/h/u/real_dir");
    fs.add_symlink(b"/h/u/proj/sub_ssh", b"/h/u/.ssh");
    fs.mkdir_all(b"/h/u/.aws");
    fs.add_file(b"/h/u/other/hl_target");
    fs.add_hard_link(b"/h/u/other/hl_target", b"/h/u/other/hl_second");
    fs.add_symlink(b"/h/u/follow_proj/to_hl", b"/h/u/other/hl_target");

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. POSIX bracket class `[[:alpha:]]` expands properly (does not truncate at inner `]`).
    let u_posix = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"~/.[[:alpha:]]sh/id_rsa")],
        vec![],
        Separator::Start,
        None,
    );
    let res_posix = resolve_command_targets(
        &[u_posix],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_posix.outcomes, "credential-read"));

    // Negated class `[!a]` inside shell glob -> Unread(NegatedGlobClass).
    let exp_neg = expand_shell_glob(
        &unquoted(b"proj/[!a]*"),
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(exp_neg.unread.contains(&UnreadReason::NegatedGlobClass));

    // 2. No-match literal fallback even when only dotfiles exist under `~/.ssh`.
    let mut dot_only_fs = FakeFs::new();
    dot_only_fs.add_file(b"/h/u/.ssh/.hidden");
    let prot_dot = default_protected(&dot_only_fs);
    let u_dot_ssh = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"~/.ssh/*")],
        vec![],
        Separator::Start,
        None,
    );
    let res_dot_ssh = resolve_command_targets(
        &[u_dot_ssh],
        &[reader_effects("cat", 2)],
        CWD,
        &prot_dot,
        &dot_only_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&res_dot_ssh.outcomes, "credential-read"));
    assert!(has_unread(&res_dot_ssh.outcomes, |r| matches!(
        r,
        UnreadReason::VariantOnlyGlobMatch { .. }
    )));

    // 3. Valid symlink to existing dir + absent child has `dangling_symlink == false`.
    let not_dangling = resolve_literal(
        b"proj/link_dir/absent_child",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        not_dangling.resolution,
        TargetResolution::Resolved {
            dangling_symlink: false,
            ..
        }
    ));

    // 2-hop dangling chain originating in `~/.ssh/k1` retains `~/.ssh/k1`'s identity -> HardDenyHit.
    let chain_dangling = resolve_literal(
        b"~/.ssh/k1",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        chain_dangling.resolution,
        TargetResolution::Resolved {
            dangling_symlink: true,
            ..
        }
    ));
    assert!(matches!(
        check_target(&chain_dangling, &prot, &mut budget)
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(_)
    ));

    // 4. `~/.ssh/sub/key.pub` keeps `.pub` exception (Clear), while `~/.ssh/sub/secret_key`
    //    and its hard link `proj/hl_sub_secret` are HardDenyHit.
    let pub_sub = resolve_subject_paths(
        &["~/.ssh/sub/key.pub".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        all_clear(&pub_sub.outcomes),
        "~/.ssh/sub/key.pub must stay Clear, got {:?}",
        pub_sub.outcomes
    );
    let hl_sub = resolve_subject_paths(
        &["proj/hl_sub_secret".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&hl_sub.outcomes, "credential-read"));

    // 5. `Glob(paths=["proj"], glob="sub_ssh/*")` follows symlinked dir `proj/sub_ssh -> ~/.ssh` -> HardDenyHit.
    let glob_sym_dir = resolve_subject_paths(
        &["proj".to_string()],
        Some("sub_ssh/*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&glob_sym_dir.outcomes, "credential-read"));

    // 6. `Search(paths=["~"], glob=".zsh_sessions/*.foo")` matches ASK_TREES prefix -> StoreHit.
    let zsh_tree = resolve_subject_paths(
        &["~".to_string()],
        Some(".zsh_sessions/*.foo"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_store_hit(&zsh_tree.outcomes));

    // 7. Escaping selector probe on absent credential: `Search(paths=["proj"], glob="../.aws/credentia?s")` -> HardDenyHit (BestEffort).
    let esc_probe = resolve_subject_paths(
        &["proj".to_string()],
        Some("../.aws/credentia?s"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(esc_probe.outcomes.iter().any(|r| matches!(
        &r.outcome,
        PartOutcome::HardDenyHit(h)
            if h.hard_deny_id == Some("credential-read") && h.source == HitSource::BestEffort
    )));

    // 8. `cd nonexistent; cat id_rsa` starting in `~/.ssh` must NOT move cwd to `/h/u/.ssh/nonexistent`!
    let cd_missing = unit(
        0,
        vec![unquoted(b"cd"), unquoted(b"nonexistent")],
        vec![],
        Separator::Start,
        None,
    );
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let cat_id = unit(
        1,
        vec![unquoted(b"cat"), unquoted(b"id_rsa")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_cd_fail = resolve_command_targets(
        &[cd_missing, cat_id],
        &[cd_eff, reader_effects("cat", 2)],
        b"/h/u/.ssh",
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_cd_fail.outcomes, |r| matches!(
        r,
        UnreadReason::UnknownCwd
    )));

    // 9. Firmlink-prefixed process-dependent path `/System/Volumes/Data/dev/fd/3` -> ProcessDependentPath.
    let firmlink_fd = resolve_literal(
        b"/System/Volumes/Data/dev/fd/3",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        firmlink_fd.resolution,
        TargetResolution::Unread(UnreadReason::ProcessDependentPath { .. })
    ));

    // 10. Followed-link walk propagates `multiply_linked_file` for symlinked hard-linked regular files.
    let follow_root = resolve_literal(
        b"follow_proj",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let follow_res = check_recursive_root(
        &follow_root,
        LinkPolicy {
            at_root: true,
            below_root: true,
        },
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(follow_res.multiply_linked_file);
}

// ---------------------------------------------------------------------------
// 5. Rework Round 2 regressions (all 14 review-round1 findings & test gaps)
// ---------------------------------------------------------------------------

fn has_exhausted(outcomes: &[PartResult], expected: ExhaustReason) -> bool {
    outcomes
        .iter()
        .any(|r| matches!(r.outcome, PartOutcome::Exhausted(reason) if reason == expected))
}

#[test]
fn round2_finding01_hit_preserved_after_later_exhaustion() {
    // Round 3 (review round 2, finding 1): the previous version measured its
    // baseline on a cold `SharedSensitive` cache and then ran on a warm one,
    // so "baseline minus 25" left budget to spare and never exhausted. Each
    // collector is now measured warm (two identical runs must cost the same),
    // and then run with exactly one unit less than its full cost: the charge
    // that fails is the run's last one, which comes after the first hit, so
    // the hit must stand and an Exhausted part must be appended (§8).
    fn cost_of(run: &mut dyn FnMut(&mut ComputeBudget)) -> u64 {
        let mut warm = ComputeBudget::with_default_limits();
        run(&mut warm);
        let mut b1 = ComputeBudget::with_default_limits();
        run(&mut b1);
        let mut b2 = ComputeBudget::with_default_limits();
        run(&mut b2);
        assert_eq!(
            b1.remaining_units(),
            b2.remaining_units(),
            "warm runs must cost the same"
        );
        limits::COMPUTE_BUDGET_UNITS - b1.remaining_units()
    }

    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/ordinary");
    fs.add_file(b"/h/u/.aws/credentials");
    for i in 0..8 {
        fs.add_file(format!("/h/u/.aws/extra_{i}.txt").as_bytes());
    }
    let prot = default_protected(&fs);
    let paths = ["~/.ssh/id_rsa".to_string(), "ordinary".to_string()];

    // 1. Subject collector: `["~/.ssh/id_rsa", "ordinary"]`.
    let subj_cost = cost_of(&mut |b| {
        let mut caps = FsCaps::with_default_limits();
        resolve_subject_paths(
            &paths,
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut caps,
            b,
        )
        .expect("full budget");
    });
    let mut caps = FsCaps::with_default_limits();
    let mut tight = ComputeBudget::new(subj_cost - 1, limits::COMPUTE_BUDGET_ALLOC_BYTES);
    let subj = resolve_subject_paths(
        &paths,
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut tight,
    )
    .expect("earlier HardDenyHit must not be discarded as Err(Exhausted)");
    assert!(
        has_hard_deny(&subj.outcomes, "credential-read"),
        "expected HardDenyHit preserved, got {:?}",
        subj.outcomes
    );
    assert!(
        has_exhausted(&subj.outcomes, ExhaustReason::ComputeBudget),
        "expected Exhausted appended, got {:?}",
        subj.outcomes
    );

    // 2. Command collector: `cat ~/.ssh/id_rsa; cat ordinary`.
    let units = [
        unit(
            0,
            vec![unquoted(b"cat"), unquoted(b"~/.ssh/id_rsa")],
            vec![],
            Separator::Start,
            None,
        ),
        unit(
            1,
            vec![unquoted(b"cat"), unquoted(b"ordinary")],
            vec![],
            Separator::Semi,
            None,
        ),
    ];
    let effects = [reader_effects("cat", 2), reader_effects("cat", 2)];
    let cmd_cost = cost_of(&mut |b| {
        let mut caps = FsCaps::with_default_limits();
        resolve_command_targets(&units, &effects, CWD, &prot, &fs, &mut caps, b)
            .expect("full budget");
    });
    let mut caps2 = FsCaps::with_default_limits();
    let mut tight_cmd = ComputeBudget::new(cmd_cost - 1, limits::COMPUTE_BUDGET_ALLOC_BYTES);
    let cmd = resolve_command_targets(
        &units,
        &effects,
        CWD,
        &prot,
        &fs,
        &mut caps2,
        &mut tight_cmd,
    )
    .expect("earlier command HardDenyHit must not be discarded on later Exhausted");
    assert!(has_hard_deny(&cmd.outcomes, "credential-read"));
    assert!(has_exhausted(&cmd.outcomes, ExhaustReason::ComputeBudget));

    // 3. Recursive collector: `~/.aws` establishes its S8 HardDenyHit before
    //    the hard-link walk, which then runs out.
    let mut caps3 = FsCaps::with_default_limits();
    let mut plenty = ComputeBudget::with_default_limits();
    let aws_root = resolve_literal(
        b"~/.aws",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps3,
        &mut plenty,
    )
    .unwrap();
    let rec_cost = cost_of(&mut |b| {
        let mut caps = FsCaps::with_default_limits();
        let full = check_recursive_root(
            &aws_root,
            LinkPolicy::default(),
            &[],
            &prot,
            &fs,
            &mut caps,
            b,
        )
        .expect("full budget");
        assert!(has_hard_deny(&full.outcomes, "credential-read"));
    });
    let mut rec_c = FsCaps::with_default_limits();
    let mut tight_rec_b = ComputeBudget::new(rec_cost - 1, limits::COMPUTE_BUDGET_ALLOC_BYTES);
    let rec = check_recursive_root(
        &aws_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut rec_c,
        &mut tight_rec_b,
    )
    .expect("S8 HardDenyHit must be preserved when the later hard-link walk exhausts");
    assert!(has_hard_deny(&rec.outcomes, "credential-read"));
    assert!(has_exhausted(&rec.outcomes, ExhaustReason::ComputeBudget));
}

#[test]
fn round2_finding02_exempt_root_identity_walk_preserves_s8_exemptions() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.aws/credentials");
    fs.add_file(b"/h/u/.config/gh/hosts.yml");
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/.config/ordinary_a");
    fs.add_hard_link(b"/h/u/.config/ordinary_a", b"/h/u/.config/ordinary_b");

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    for exempt in [b"~/.config".as_slice(), b"~".as_slice(), b"/h".as_slice()] {
        let root = resolve_literal(
            exempt,
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        let res = check_recursive_root(
            &root,
            LinkPolicy::default(),
            &[],
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            !has_any_hard_deny(&res.outcomes),
            "exempt root {:?} must NOT HardDeny, got {:?}",
            String::from_utf8_lossy(exempt),
            res.outcomes
        );
        assert!(
            has_store_hit(&res.outcomes),
            "exempt root {:?} should yield StoreHit, got {:?}",
            String::from_utf8_lossy(exempt),
            res.outcomes
        );
        assert!(
            res.multiply_linked_file,
            "hard-linked ordinary file under exempt root {:?} still sets multiply_linked_file",
            String::from_utf8_lossy(exempt)
        );
    }
}

#[test]
fn round2_finding03_non_utf8_filter_matches_symlink_to_credential() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/proj/key\xff", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // `Glob(paths=["proj"], glob="key*")` selects `proj/key\xff` -> HardDenyHit.
    let res = resolve_subject_paths(
        &["proj".to_string()],
        Some("key*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "non-UTF-8 selected alias must HardDeny, got {:?}",
        res.outcomes
    );

    // Same for `rg -g 'key*'` and `grep --include 'key*'` via `check_recursive_root`.
    let proj_root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::Operand {
            unit: UnitIndex(0),
            argv_index: 2,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    for dialect in [FilterDialect::RgGlob, FilterDialect::GrepInclude] {
        let f = SearchFilter {
            dialect,
            pattern: unquoted(b"key*"),
            case_insensitive: false,
            argv_index: Some(1),
        };
        let rec = check_recursive_root(
            &proj_root,
            LinkPolicy::default(),
            &[f],
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            has_hard_deny(&rec.outcomes, "credential-read"),
            "{dialect:?} filter must select non-UTF-8 alias, got {:?}",
            rec.outcomes
        );
    }
}

#[test]
fn round2_finding04_s8_matches_listed_fold_credential_spellings() {
    // Case-sensitive fake with ONLY uppercase `/h/u/.aws/CREDENTIALS`.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.aws/CREDENTIALS");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let aws_root = resolve_literal(
        b"~/.aws",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();

    // Unfiltered recursive read of `~/.aws` -> S8 HardDenyHit.
    let unfilt = check_recursive_root(
        &aws_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&unfilt.outcomes, "credential-read"),
        "expected S8 HardDenyHit for .aws/CREDENTIALS, got {:?}",
        unfilt.outcomes
    );

    // Filtered to `*.rs` -> S8 still HardDenyHit!
    let filter_rs = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let filt = check_recursive_root(
        &aws_root,
        LinkPolicy::default(),
        &[filter_rs],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&filt.outcomes, "credential-read"),
        "filtered recursive read of ~/.aws with CREDENTIALS must HardDeny, got {:?}",
        filt.outcomes
    );

    // Hard link to `.aws/CREDENTIALS` is also recorded by `build_protected_set`.
    fs.add_hard_link(b"/h/u/.aws/CREDENTIALS", b"/h/u/proj/hl_creds");
    let prot2 = default_protected(&fs);
    let hl_res = resolve_subject_paths(
        &["proj/hl_creds".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot2,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&hl_res.outcomes, "credential-read"));
}

#[test]
fn round2_finding05_browser_s8_deeper_levels_and_depth_cap_unread() {
    let mut fs = FakeFs::new();
    // 4 levels below `~/.config/google-chrome`: a/b/c/Cookies.
    fs.add_file(b"/h/u/.config/google-chrome/a/b/c/Cookies");
    // 17 levels below `~/.config/chromium` (> WALK_MAX_DEPTH = 16).
    let mut deep_path = b"/h/u/.config/chromium".to_vec();
    for i in 0..=(limits::WALK_MAX_DEPTH as usize) {
        deep_path.extend_from_slice(format!("/d{i}").as_bytes());
    }
    deep_path.extend_from_slice(b"/Cookies");
    fs.add_file(&deep_path);

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let chrome_root = resolve_literal(
        b"~/.config/google-chrome",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let chrome_res = check_recursive_root(
        &chrome_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&chrome_res.outcomes, "credential-read"),
        "a/b/c/Cookies under google-chrome must S8 HardDeny, got {:?}",
        chrome_res.outcomes
    );

    let chromium_root = resolve_literal(
        b"~/.config/chromium",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let chromium_res = check_recursive_root(
        &chromium_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_unread(&chromium_res.outcomes, |r| *r
            == UnreadReason::WalkCapReached(FsCap::WalkDepth)),
        "exceeding WALK_MAX_DEPTH in browser S8 scan must emit Unread(WalkCapReached(WalkDepth)), got {:?}",
        chromium_res.outcomes
    );
}

#[test]
fn round2_finding06_dangling_protected_entries_outside_ssh() {
    let mut fs = FakeFs::new();
    fs.add_symlink(b"/h/u/.aws/credentials", b"/tmp/missing_aws");
    fs.add_symlink(b"/h/u/.gem/credentials", b"/tmp/missing_gem");
    fs.add_symlink(b"/h/u/.local/share/atrium", b"/tmp/missing_atrium");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let aws = resolve_subject_paths(
        &["~/.aws/credentials".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&aws.outcomes, "credential-read"),
        "dangling ~/.aws/credentials must HardDeny, got {:?}",
        aws.outcomes
    );

    let gem = resolve_subject_paths(
        &["~/.gem/credentials".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_store_hit(&gem.outcomes),
        "dangling ~/.gem/credentials must StoreHit, got {:?}",
        gem.outcomes
    );
    assert!(!has_any_hard_deny(&gem.outcomes));

    let atrium = resolve_subject_paths(
        &["~/.local/share/atrium".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&atrium.outcomes, "atrium-self"),
        "dangling Atrium data path must HardDeny(atrium-self), got {:?}",
        atrium.outcomes
    );
}

#[test]
fn round2_finding07_write_only_hard_link_aliases_in_resolver_flows() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/config");
    fs.add_file(b"/h/u/.ssh/authorized_keys");
    fs.add_file(b"/h/u/.ssh/id_rsa.pub");
    fs.add_file(b"/h/u/.config/atrium/config.toml");
    fs.add_file(b"/h/u/proj/input.txt");
    fs.add_hard_link(b"/h/u/.ssh/config", b"/h/u/proj/alias_ssh_cfg");
    fs.add_hard_link(b"/h/u/.ssh/authorized_keys", b"/h/u/proj/alias_auth");
    fs.add_hard_link(
        b"/h/u/.config/atrium/config.toml",
        b"/h/u/proj/alias_atrium",
    );

    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. Writing through hard-linked aliases -> HardDenyHit!
    for (alias, expected_id) in [
        ("proj/alias_ssh_cfg", "credential-read"),
        ("proj/alias_auth", "credential-read"),
        ("proj/alias_atrium", "atrium-self"),
    ] {
        let w = resolve_subject_paths(
            &[alias.to_string()],
            None,
            false,
            AccessMode::Write,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            has_hard_deny(&w.outcomes, expected_id),
            "Write via hard-linked alias {alias} must HardDeny({expected_id}), got {:?}",
            w.outcomes
        );
    }

    // 2. Reading through those same aliases -> Clear + multiply_linked_file (NOT HardDeny!).
    for alias in ["proj/alias_ssh_cfg", "proj/alias_atrium"] {
        let r = resolve_subject_paths(
            &[alias.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        assert!(
            all_clear(&r.outcomes),
            "Read via hard-linked write-only alias {alias} must stay Clear, got {:?}",
            r.outcomes
        );
        assert!(r.multiply_linked_file);
    }

    // 3. Command output redirect to hard-linked write-only alias -> HardDenyHit!
    let u_redir = unit(
        0,
        vec![unquoted(b"cat"), unquoted(b"proj/input.txt")],
        vec![ModelRedirect::Write {
            target: unquoted(b"proj/alias_ssh_cfg"),
        }],
        Separator::Start,
        None,
    );
    let cmd_res = resolve_command_targets(
        &[u_redir],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(has_hard_deny(&cmd_res.outcomes, "credential-read"));

    // 4. Writing to `~/.ssh/id_rsa.pub` keeps its `.pub` exception.
    let pub_w = resolve_subject_paths(
        &["~/.ssh/id_rsa.pub".to_string()],
        None,
        false,
        AccessMode::Write,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(all_clear(&pub_w.outcomes));
}

#[test]
fn round2_finding08_canonicalization_preserves_listed_protected_spelling() {
    // Case-sensitive fake with NO lowercase `.ssh` tree; `.SSH/ID_RSA` is a
    // symlink to an ordinary file.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/ordinary.txt");
    fs.add_symlink(b"/h/u/.SSH/ID_RSA", b"/h/u/ordinary.txt");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let t = resolve_literal(
        b"~/.SSH/ID_RSA",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let checked = check_target(&t, &prot, &mut budget).unwrap();
    assert!(
        matches!(
            checked.outcome,
            PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
        ),
        "~/.SSH/ID_RSA -> ordinary.txt must HardDeny, got {:?}",
        checked.outcome
    );
}

#[test]
fn round2_finding09_unicode_normalization_u01fb_and_independent_conformance() {
    // 1. Case-sensitive fake: Atrium data root containing U+01FB (`ǻ`),
    //    checked via its NFD spelling `a\u{030A}\u{0301}` -> Unread(UnlistedNameEquivalence).
    let mut cs_fs = FakeFs::new();
    cs_fs.mkdir_all("/h/u/\u{01FB}/atrium".as_bytes());
    cs_fs.add_file("/h/u/a\u{030A}\u{0301}/atrium/db".as_bytes());
    cs_fs.add_file("/h/u/\u{01FB}/atrium/db".as_bytes());
    cs_fs.add_file("/h/u/proj/a\u{030A}\u{0301}.txt".as_bytes());
    // Uncovered non-Latin precomposed character (Tibetan U+0F43 vs NFD U+0F42 U+0FB7).
    cs_fs.mkdir_all("/h/u/\u{0F43}/atrium".as_bytes());
    cs_fs.add_file("/h/u/\u{0F42}\u{0FB7}/atrium/db".as_bytes());
    // Hangul NFC (`가` U+AC00) vs NFD (`\u{1100}\u{1161}`) and CCC reordering.
    cs_fs.mkdir_all("/h/u/\u{AC00}/atrium".as_bytes());
    cs_fs.add_file("/h/u/\u{1100}\u{1161}/atrium/db".as_bytes());
    cs_fs.mkdir_all("/h/u/e\u{0327}\u{0301}/atrium".as_bytes());
    cs_fs.add_file("/h/u/e\u{0301}\u{0327}/atrium/db".as_bytes());
    // Distinct Latin-1 vowels (à vs á) stay Clear.
    cs_fs.mkdir_all("/h/u/\u{00E0}/atrium".as_bytes());
    cs_fs.add_file("/h/u/\u{00E1}/atrium/db".as_bytes());

    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();
    let prot = build_protected_set(
        HOME,
        CWD,
        vec![
            "/h/u/\u{01FB}/atrium".as_bytes().to_vec(),
            "/h/u/\u{0F43}/atrium".as_bytes().to_vec(),
            "/h/u/\u{AC00}/atrium".as_bytes().to_vec(),
            "/h/u/e\u{0327}\u{0301}/atrium".as_bytes().to_vec(),
            "/h/u/\u{00E0}/atrium".as_bytes().to_vec(),
        ],
        vec![],
        FoldRules::REV4,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();

    for nfd_path in [
        "/h/u/a\u{030A}\u{0301}/atrium/db",
        "/h/u/\u{0F42}\u{0FB7}/atrium/db",
        "/h/u/\u{1100}\u{1161}/atrium/db",
        "/h/u/e\u{0301}\u{0327}/atrium/db",
    ] {
        let t = resolve_literal(
            nfd_path.as_bytes(),
            CWD,
            HOME,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &cs_fs,
            &mut caps,
            &mut budget,
        )
        .unwrap();
        let res = check_target(&t, &prot, &mut budget).unwrap();
        assert!(
            matches!(
                res.outcome,
                PartOutcome::Unread(UnreadReason::UnlistedNameEquivalence { .. })
            ),
            "expected UnlistedNameEquivalence for {nfd_path:?}, got {:?}",
            res.outcome
        );
    }

    // Exact NFC U+01FB stays HardDenyHit (never downgraded).
    let exact_u01fb = resolve_literal(
        "/h/u/\u{01FB}/atrium/db".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        check_target(&exact_u01fb, &prot, &mut budget)
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));

    // An ordinary NFD file outside every protected path stays Clear.
    let ordinary = resolve_literal(
        "/h/u/proj/a\u{030A}\u{0301}.txt".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert_eq!(
        check_target(&ordinary, &prot, &mut budget).unwrap().outcome,
        PartOutcome::Clear
    );

    // Round 3 (review round 2, finding 2): in this combined fixture the
    // protected set holds Tibetan U+0F43, which the exact table does not
    // decompose, so comparing it with `á` takes §11 item 13's conservative
    // fallback: Unread is the contract's verdict (no hit, nothing downgraded).
    let acute = resolve_literal(
        "/h/u/\u{00E1}/atrium/db".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &cs_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        check_target(&acute, &prot, &mut budget).unwrap().outcome,
        PartOutcome::Unread(UnreadReason::UnlistedNameEquivalence { .. })
    ));

    // With only covered components in the protected set, the distinct
    // Latin-1 vowels `à` and `á` are not equivalent under any listed or
    // unlisted equivalence: Clear.
    let mut covered_fs = FakeFs::new();
    covered_fs.mkdir_all("/h/u/\u{00E0}/atrium".as_bytes());
    covered_fs.add_file("/h/u/\u{00E1}/atrium/db".as_bytes());
    let covered_prot = build_protected_set(
        HOME,
        CWD,
        vec!["/h/u/\u{00E0}/atrium".as_bytes().to_vec()],
        vec![],
        FoldRules::REV4,
        &covered_fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    let acute_alone = resolve_literal(
        "/h/u/\u{00E1}/atrium/db".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &covered_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert_eq!(
        check_target(&acute_alone, &covered_prot, &mut budget)
            .unwrap()
            .outcome,
        PartOutcome::Clear
    );

    // 2. Independent normalizing fake (not reusing production folding):
    //    checking NFD `a\u{030A}\u{0301}` resolves to stored NFC `ǻ` inode -> HardDenyHit.
    let mut nfd_fs = FakeFs::nfc_nfd_insensitive();
    nfd_fs.add_equivalent_component("\u{0F43}".as_bytes(), "\u{0F42}\u{0FB7}".as_bytes());
    nfd_fs.add_file("/h/u/\u{01FB}/atrium/db".as_bytes());
    let prot_nfd = build_protected_set(
        HOME,
        CWD,
        vec!["/h/u/\u{01FB}/atrium".as_bytes().to_vec()],
        vec![],
        FoldRules::REV4,
        &nfd_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    let t_norm = resolve_literal(
        "/h/u/a\u{030A}\u{0301}/atrium/db".as_bytes(),
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &nfd_fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(matches!(
        check_target(&t_norm, &prot_nfd, &mut budget)
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));
}

#[test]
fn round2_finding10_global_fs_caps_in_hard_link_walk_are_unread() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/proj/a.txt");
    let prot = default_protected(&fs);

    let mut init_caps = FsCaps::with_default_limits();
    let mut init_budget = ComputeBudget::with_default_limits();
    let proj_root = resolve_literal(
        b"proj",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut init_caps,
        &mut init_budget,
    )
    .unwrap();

    // Zero dir opens -> Unread(WalkCapReached(DirOpens)), NEVER Clear!
    let mut zero_dir_opens = FsCaps::new(100, 0, 100, 100, 100);
    let mut budget = ComputeBudget::with_default_limits();
    let res_dir = check_recursive_root(
        &proj_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut zero_dir_opens,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_unread(&res_dir.outcomes, |r| *r
            == UnreadReason::WalkCapReached(FsCap::DirOpens)),
        "zero dir_opens in hard-link walk must yield WalkCapReached(DirOpens), got {:?}",
        res_dir.outcomes
    );

    // Zero stats -> Unread(WalkCapReached(Stats)), NEVER Clear!
    let mut zero_stats = FsCaps::new(100, 10, 0, 100, 100);
    let res_stats = check_recursive_root(
        &proj_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut zero_stats,
        &mut budget,
    )
    .unwrap();
    assert!(has_unread(&res_stats.outcomes, |r| *r
        == UnreadReason::WalkCapReached(FsCap::Stats)));

    // Local hard-link walk cutoff (> HARD_LINK_WALK_ENTRIES) still counts as Clear (§8).
    let mut big_fs = FakeFs::new();
    for i in 0..(limits::HARD_LINK_WALK_ENTRIES + 5) {
        big_fs.add_file(format!("/h/u/big/f{i:05}.txt").as_bytes());
    }
    let big_prot = default_protected(&big_fs);
    let mut big_caps = FsCaps::with_default_limits();
    let mut big_budget = ComputeBudget::with_default_limits();
    let big_root = resolve_literal(
        b"big",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &big_fs,
        &mut big_caps,
        &mut big_budget,
    )
    .unwrap();
    let big_res = check_recursive_root(
        &big_root,
        LinkPolicy::default(),
        &[],
        &big_prot,
        &big_fs,
        &mut big_caps,
        &mut big_budget,
    )
    .unwrap();
    assert!(
        all_clear(&big_res.outcomes),
        "local HARD_LINK_WALK_ENTRIES cutoff should stay Clear, got {:?}",
        big_res.outcomes
    );
}

#[cfg(unix)]
#[test]
fn round2_finding11_budgets_all_fs_caps_and_small_nonzero_alloc() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();
    std::fs::create_dir_all(fake_home.join("proj")).unwrap();
    std::fs::write(fake_home.join("proj/ordinary.txt"), b"hello").unwrap();
    symlink(
        fake_home.join("proj/ordinary.txt"),
        fake_home.join("proj/link_ordinary"),
    )
    .unwrap();

    let resolver = FsResolver::new();
    // Review 4, finding 7: discovery runs from `/`, so the build lists the
    // temporary folder's parent, whose size is the host's. The build is its
    // own phase with its own unbounded caps and budget (P5 gives the builder
    // its own caps too); the assertions below get fresh default ones.
    let prot = build_protected_set(
        &home_bytes,
        &home_bytes,
        vec![],
        vec![],
        FoldRules::REV4,
        &resolver,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 1. `check_target` on a Clear target fails with 0 AND with small nonzero alloc budgets!
    let clear_target = resolve_literal(
        b"proj/ordinary.txt",
        &home_bytes,
        &home_bytes,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &resolver,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    for alloc in [0usize, 4usize] {
        let mut small = ComputeBudget::new(10_000, alloc);
        let err = check_target(&clear_target, &prot, &mut small).unwrap_err();
        assert_eq!(
            err.reason,
            ExhaustReason::AllocationBudget,
            "check_target must exhaust on alloc={alloc}"
        );
    }

    // 2. Small nonzero alloc budgets fail BEFORE allocating in real `FsResolver`.
    let file_path = fake_home.join("proj/ordinary.txt");
    let link_path = fake_home.join("proj/link_ordinary");
    let dir_path = fake_home.join("proj");

    let mut small_rl = ComputeBudget::new(10_000, 4);
    assert_eq!(
        resolver.read_link(link_path.as_os_str().as_bytes(), &mut caps, &mut small_rl),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );

    let mut small_canon = ComputeBudget::new(10_000, 4);
    assert_eq!(
        resolver.canonicalize(
            file_path.as_os_str().as_bytes(),
            &mut caps,
            &mut small_canon
        ),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );

    let mut small_rd = ComputeBudget::new(10_000, 4);
    assert_eq!(
        resolver.read_dir(dir_path.as_os_str().as_bytes(), &mut caps, &mut small_rd),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );

    // 3. Exercise every global `FsCap` individually on real `FsResolver`.
    let mut plenty = ComputeBudget::with_default_limits();
    assert_eq!(
        resolver.read_dir(
            dir_path.as_os_str().as_bytes(),
            &mut FsCaps::new(0, 10, 10, 10, 10),
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::EntriesRead
        }))
    );
    assert_eq!(
        resolver.read_dir(
            dir_path.as_os_str().as_bytes(),
            &mut FsCaps::new(10, 0, 10, 10, 10),
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::DirOpens
        }))
    );
    assert_eq!(
        resolver.stat(
            file_path.as_os_str().as_bytes(),
            &mut FsCaps::new(10, 10, 0, 10, 10),
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached { cap: FsCap::Stats }))
    );
    assert_eq!(
        resolver.read_link(
            link_path.as_os_str().as_bytes(),
            &mut FsCaps::new(10, 10, 10, 0, 10),
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::LinkReads
        }))
    );
    assert_eq!(
        resolver.canonicalize(
            file_path.as_os_str().as_bytes(),
            &mut FsCaps::new(10, 10, 10, 10, 0),
            &mut plenty
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::Canonicalizations
        }))
    );
}

#[test]
fn round2_finding12_unclosed_brackets_parse_linearly() {
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/proj");
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    // 8,192 unquoted `[` bytes — well below MAX_BYTES; must parse linearly
    // without exhausting the default compute budget (§8).
    let mut raw = b"proj/".to_vec();
    raw.extend(std::iter::repeat_n(b'[', 8_192));
    let word = unquoted(&raw);

    let start_units = budget.remaining_units();
    let exp = expand_shell_glob(
        &word,
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget,
    )
    .expect("8,192 unclosed `[` bytes must not exhaust default compute budget");
    let spent = start_units - budget.remaining_units();
    assert!(
        spent < 500_000,
        "expected linear compute for 8,192 `[` bytes, spent {spent}"
    );
    assert!(!exp.exact_matches.is_empty());

    // 4,096 unclosed `[` bytes followed by a POSIX class `[:alpha:]` also stays linear.
    let mut raw_posix = b"proj/".to_vec();
    raw_posix.extend(std::iter::repeat_n(b'[', 4_096));
    raw_posix.extend_from_slice(b"[:alpha:]");
    let mut budget2 = ComputeBudget::with_default_limits();
    let start2 = budget2.remaining_units();
    let _ = expand_shell_glob(
        &unquoted(&raw_posix),
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut caps,
        &mut budget2,
    )
    .expect("unclosed `[` prefix before POSIX class must parse linearly");
    let spent2 = start2 - budget2.remaining_units();
    assert!(spent2 < 500_000, "expected linear compute, spent {spent2}");
}

#[test]
fn round2_finding13_nested_shell_cwd_scope_and_isolation() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/id_rsa");
    fs.add_file(b"/h/u/b");
    fs.mkdir_all(b"/h/u/sub");
    fs.mkdir_all(b"/h/u/other");
    fs.add_symlink(b"/h/u/sub/key", b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/other/key");
    let prot = default_protected(&fs);
    let mut caps = FsCaps::with_default_limits();
    let mut budget = ComputeBudget::with_default_limits();

    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let sh_eff = ToolEffects {
        tool_name: Some("sh"),
        subcommand: None,
        roles: vec![OperandRole::Command, OperandRole::Flag, OperandRole::Code],
        operand_access: vec![AccessMode::Read, AccessMode::Read, AccessMode::Read],
        writes: false,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };

    // 1. `cd sub; sh -c 'cat key'; cd other` with child unit APPENDED after outer `cd other`:
    //    child `cat key` must resolve at `/h/u/sub` -> HardDenyHit!
    let u0_cd_sub = unit(
        0,
        vec![unquoted(b"cd"), unquoted(b"sub")],
        vec![],
        Separator::Start,
        None,
    );
    let u1_sh = unit(
        1,
        vec![unquoted(b"sh"), unquoted(b"-c"), single_quoted(b"cat key")],
        vec![],
        Separator::Semi,
        None,
    );
    let u2_cd_other = unit(
        2,
        vec![unquoted(b"cd"), unquoted(b"other")],
        vec![],
        Separator::Semi,
        None,
    );
    let u3_child_cat = CommandUnit {
        index: UnitIndex(3),
        argv: vec![unquoted(b"cat"), unquoted(b"key")],
        removed_wrappers: vec![],
        redirects: vec![],
        separator_before: Separator::Start,
        pipeline_id: None,
        depth: 1,
        parent_unit: Some(UnitIndex(1)),
    };
    let res_appended = resolve_command_targets(
        &[u0_cd_sub, u1_sh, u2_cd_other, u3_child_cat],
        &[
            cd_eff.clone(),
            sh_eff.clone(),
            cd_eff.clone(),
            reader_effects("cat", 2),
        ],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(
        has_hard_deny(&res_appended.outcomes, "credential-read"),
        "appended child `cat key` must inherit parent's `sub` cwd -> HardDenyHit, got {:?}",
        res_appended.outcomes
    );

    // 2. `sh -c 'cd ~/.ssh; cat id_rsa'; cat id_rsa`:
    //    child `cd ~/.ssh` must NOT leak into outer `cat id_rsa` (which reads ordinary `/h/u/id_rsa`)!
    let p0_sh = unit(
        0,
        vec![
            unquoted(b"sh"),
            unquoted(b"-c"),
            single_quoted(b"cd ~/.ssh; cat id_rsa"),
        ],
        vec![],
        Separator::Start,
        None,
    );
    let p1_child_cd = CommandUnit {
        index: UnitIndex(1),
        argv: vec![unquoted(b"cd"), unquoted(b"~/.ssh")],
        removed_wrappers: vec![],
        redirects: vec![],
        separator_before: Separator::Start,
        pipeline_id: None,
        depth: 1,
        parent_unit: Some(UnitIndex(0)),
    };
    let p2_child_cat = CommandUnit {
        index: UnitIndex(2),
        argv: vec![unquoted(b"cat"), unquoted(b"id_rsa")],
        removed_wrappers: vec![],
        redirects: vec![],
        separator_before: Separator::Semi,
        pipeline_id: None,
        depth: 1,
        parent_unit: Some(UnitIndex(0)),
    };
    let p3_outer_cat = unit(
        3,
        vec![unquoted(b"cat"), unquoted(b"id_rsa")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_isolated = resolve_command_targets(
        &[p0_sh, p1_child_cd, p2_child_cat, p3_outer_cat],
        &[
            sh_eff.clone(),
            cd_eff.clone(),
            reader_effects("cat", 2),
            reader_effects("cat", 2),
        ],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(res_isolated.outcomes.iter().any(|r| {
        r.part
            == PartId::Operand {
                unit: UnitIndex(2),
                argv_index: 1,
            }
            && matches!(r.outcome, PartOutcome::HardDenyHit(_))
    }));
    assert!(
        res_isolated.outcomes.iter().any(|r| {
            r.part
                == PartId::Operand {
                    unit: UnitIndex(3),
                    argv_index: 1,
                }
                && r.outcome == PartOutcome::Clear
        }),
        "outer `cat id_rsa` must resolve at `/h/u` (Clear), not child's `~/.ssh`: {:?}",
        res_isolated.outcomes
    );

    // 3. `sh -c 'cd -; cat b'; cat b`: child `cd -` UnknownCwd stays isolated from outer `cat b`.
    let q0_sh = unit(
        0,
        vec![
            unquoted(b"sh"),
            unquoted(b"-c"),
            single_quoted(b"cd -; cat b"),
        ],
        vec![],
        Separator::Start,
        None,
    );
    let q1_child_cd_dash = CommandUnit {
        index: UnitIndex(1),
        argv: vec![unquoted(b"cd"), unquoted(b"-")],
        removed_wrappers: vec![],
        redirects: vec![],
        separator_before: Separator::Start,
        pipeline_id: None,
        depth: 1,
        parent_unit: Some(UnitIndex(0)),
    };
    let q2_child_cat = CommandUnit {
        index: UnitIndex(2),
        argv: vec![unquoted(b"cat"), unquoted(b"b")],
        removed_wrappers: vec![],
        redirects: vec![],
        separator_before: Separator::Semi,
        pipeline_id: None,
        depth: 1,
        parent_unit: Some(UnitIndex(0)),
    };
    let q3_outer_cat = unit(
        3,
        vec![unquoted(b"cat"), unquoted(b"b")],
        vec![],
        Separator::Semi,
        None,
    );
    let res_dash = resolve_command_targets(
        &[q0_sh, q1_child_cd_dash, q2_child_cat, q3_outer_cat],
        &[
            sh_eff,
            cd_eff,
            reader_effects("cat", 2),
            reader_effects("cat", 2),
        ],
        CWD,
        &prot,
        &fs,
        &mut caps,
        &mut budget,
    )
    .unwrap();
    assert!(res_dash.outcomes.iter().any(|r| {
        r.part
            == PartId::Operand {
                unit: UnitIndex(2),
                argv_index: 1,
            }
            && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
    }));
    assert!(
        res_dash.outcomes.iter().any(|r| {
            r.part
                == PartId::Operand {
                    unit: UnitIndex(3),
                    argv_index: 1,
                }
                && r.outcome == PartOutcome::Clear
        }),
        "outer `cat b` must not inherit child's UnknownCwd: {:?}",
        res_dash.outcomes
    );
}

// ---------------------------------------------------------------------------
// 6. Rework Round 3 regressions (review round 2 and the open round-1 findings)
// ---------------------------------------------------------------------------

fn build_with(fs: &dyn PathResolver, data: &[&[u8]], protected: &[&[u8]]) -> ProtectedSet {
    build_protected_set(
        HOME,
        CWD,
        data.iter().map(|d| d.to_vec()).collect(),
        protected.iter().map(|d| d.to_vec()).collect(),
        FoldRules::REV4,
        fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("build_protected_set fits default budget")
}

fn default_build(fs: &dyn PathResolver) -> ProtectedSet {
    build_with(
        fs,
        &[b"/h/u/.local/share/atrium"],
        &[b"/h/u/.config/atrium"],
    )
}

fn subject(
    path: &str,
    access: AccessMode,
    prot: &ProtectedSet,
    fs: &dyn PathResolver,
) -> crate::policy::model::ResolvedCallPaths {
    resolve_subject_paths(
        &[path.to_string()],
        None,
        false,
        access,
        prot,
        fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("fits default budget")
}

fn literal(path: &[u8], access: AccessMode, fs: &dyn PathResolver) -> crate::policy::model::Target {
    resolve_literal(
        path,
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        access,
        fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("fits default budget")
}

#[test]
fn round3_r2f3_write_only_members_are_collected_and_early_stops_are_unread() {
    // Review round 2, finding 3: a member nine levels down (past the old
    // depth-8 cutoff), hard-linked into `proj`.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.config/atrium/a/b/c/d/e/f/g/h/key");
    fs.add_hard_link(
        b"/h/u/.config/atrium/a/b/c/d/e/f/g/h/key",
        b"/h/u/proj/alias",
    );
    // A member after 1,100 siblings (past the old 1,024-entry cutoff).
    for i in 0..1100 {
        fs.add_file(format!("/h/u/.config/atrium/many/f{i:04}").as_bytes());
    }
    fs.add_file(b"/h/u/.config/atrium/many/zz_key");
    fs.add_hard_link(b"/h/u/.config/atrium/many/zz_key", b"/h/u/proj/alias2");
    let build = default_build(&fs);
    assert!(
        build.identity_gaps.is_empty(),
        "complete walk, got {:?}",
        build.identity_gaps
    );
    let prot = &build;

    for alias in ["proj/alias", "proj/alias2"] {
        // §5, D-142: a write through a hard-linked alias of a write-only
        // protected member is a hard-deny hit.
        let w = subject(alias, AccessMode::Write, prot, &fs);
        assert!(
            has_hard_deny(&w.outcomes, "atrium-self"),
            "Write {alias}: {:?}",
            w.outcomes
        );
        // Reading it is not protected; the multiply-linked flag still stands.
        let r = subject(alias, AccessMode::Read, prot, &fs);
        assert!(
            !has_any_hard_deny(&r.outcomes),
            "Read {alias}: {:?}",
            r.outcomes
        );
        assert!(r.multiply_linked_file);
    }

    // Round-1 finding 7 / CR-P2-1: the pure `check_target`, with no
    // resolver, reaches the same verdict from the `ProtectedSet` alone.
    let t = literal(b"proj/alias", AccessMode::Write, &fs);
    assert!(matches!(
        check_target(&t, prot, &mut ComputeBudget::with_default_limits()).unwrap().outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));
    let t_rw = literal(b"proj/alias", AccessMode::ReadWrite, &fs);
    assert!(matches!(
        check_target(&t_rw, prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(_)
    ));
    let t_read = literal(b"proj/alias", AccessMode::Read, &fs);
    assert_eq!(
        check_target(&t_read, prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::Clear
    );
}

#[test]
fn round5_d145_member_walk_cutoff_is_clear_and_still_asks_by_its_link_count() {
    // D-145 rule 2 (replaces round 4's `AnyTarget` expectation): members are
    // collected for hard links within the walk caps, and a cutoff there is
    // Clear, as in §5's bounded hard-link walk. The uncollected hard-linked
    // alias is still Ask in every setting (§1 step 4, multiply-linked flag).
    let mut fs = FakeFs::new();
    for i in 0..(limits::WALK_MAX_ENTRIES + 4) {
        fs.add_file(format!("/h/u/.config/atrium/big/f{i:05}").as_bytes());
    }
    fs.add_file(b"/h/u/.config/atrium/big/zz_key");
    fs.add_hard_link(b"/h/u/.config/atrium/big/zz_key", b"/h/u/proj/alias");
    fs.add_file(b"/h/u/proj/plain");
    let mut deep = b"/h/u/.config/atrium".to_vec();
    for i in 0..=(limits::WALK_MAX_DEPTH as usize) {
        deep.extend_from_slice(format!("/d{i}").as_bytes());
    }
    deep.extend_from_slice(b"/key");
    fs.add_file(&deep);
    fs.add_hard_link(&deep, b"/h/u/proj/deep_alias");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);

    for alias in ["proj/alias", "proj/deep_alias"] {
        let w = subject(alias, AccessMode::Write, &prot, &fs);
        assert!(all_clear(&w.outcomes), "{alias}: {:?}", w.outcomes);
        assert!(
            w.multiply_linked_file,
            "{alias} still asks by its link count"
        );
    }
    assert!(all_clear(
        &subject("proj/plain", AccessMode::Write, &prot, &fs).outcomes
    ));
    // Spelled through the protected folder, every member is a hit by name.
    let named = subject("~/.config/atrium/big/zz_key", AccessMode::Write, &prot, &fs);
    assert!(has_hard_deny(&named.outcomes, "atrium-self"));
}

#[test]
fn round5_d145_gaps_only_where_a_root_cannot_be_established() {
    // D-145 rule 4 (replaces round 4's walk-cap gaps).
    // (a) A large tree is not a gap: Clear stays Clear.
    let mut big = FakeFs::new();
    for i in 0..(limits::WALK_MAX_ENTRIES + 4) {
        big.add_file(format!("/h/u/.config/google-chrome/Cache/c{i:05}").as_bytes());
    }
    big.add_file(b"/h/u/proj/readme");
    let big_prot = default_build(&big);
    assert!(
        big_prot.identity_gaps.is_empty(),
        "{:?}",
        big_prot.identity_gaps
    );
    assert!(all_clear(
        &subject("proj/readme", AccessMode::Read, &big_prot, &big).outcomes
    ));

    // (b) A credential tree root that cannot be listed: a gap through it,
    //     which reaches multiply-linked targets but not ordinary ones; paths
    //     spelled through the root stay exact hits.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.gnupg/x");
    fs.set_dir_read_error(b"/h/u/.gnupg", FsIoError::PermissionDenied);
    fs.add_file(b"/h/u/proj/readme");
    fs.add_file(b"/h/u/proj/a");
    fs.add_hard_link(b"/h/u/proj/a", b"/h/u/proj/b");
    let prot = default_build(&fs);
    assert!(
        prot.identity_gaps
            .iter()
            .any(|g| matches!(g.scope, GapScope::Through(_)) && !g.write_only),
        "{:?}",
        prot.identity_gaps
    );
    assert!(all_clear(
        &subject("proj/readme", AccessMode::Read, &prot, &fs).outcomes
    ));
    assert!(has_unread(
        &subject("proj/b", AccessMode::Read, &prot, &fs).outcomes,
        |r| { matches!(r, UnreadReason::UnresolvablePath { .. }) }
    ));
    let x = subject("~/.gnupg/x", AccessMode::Read, &prot, &fs);
    assert!(has_hard_deny(&x.outcomes, "credential-read"));
    assert!(!has_unread(&x.outcomes, |_| true));

    // (c) `~/.ssh` that cannot be listed: `AnyTarget`. Every target that is
    //     not a hit is Unread; a Store hit keeps its record beside the doubt,
    //     and a single-result check reports the stricter Unread.
    let mut ssh_fs = FakeFs::new();
    ssh_fs.mkdir_all(b"/h/u/.ssh");
    ssh_fs.set_dir_read_error(b"/h/u/.ssh", FsIoError::PermissionDenied);
    ssh_fs.add_file(b"/h/u/proj/readme");
    ssh_fs.add_file(b"/h/u/.pypirc");
    ssh_fs.add_file(b"/h/u/.aws/credentials");
    let ssh_prot = default_build(&ssh_fs);
    assert!(
        ssh_prot
            .identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget && !g.write_only)
    );
    assert!(has_unread(
        &subject("proj/readme", AccessMode::Read, &ssh_prot, &ssh_fs).outcomes,
        |r| matches!(r, UnreadReason::UnresolvablePath { .. })
    ));
    let store = subject("~/.pypirc", AccessMode::Read, &ssh_prot, &ssh_fs);
    assert!(has_store_hit(&store.outcomes) && has_unread(&store.outcomes, |_| true));
    let t = literal(b"~/.pypirc", AccessMode::Read, &ssh_fs);
    assert!(matches!(
        check_target(&t, &ssh_prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::Unread(_)
    ));
    let key = subject("~/.aws/credentials", AccessMode::Read, &ssh_prot, &ssh_fs);
    assert!(has_hard_deny(&key.outcomes, "credential-read"));
    assert!(!has_unread(&key.outcomes, |_| true));
}

#[cfg(unix)]
#[test]
fn round3_r2f4_fs_resolver_makes_no_uncharged_metadata_call() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(root.join("file"), b"x").unwrap();
    symlink(root.join("file"), root.join("link")).unwrap();
    let resolver = FsResolver::new();

    // Review round 2, finding 4 & review round 9, finding 1: with no stat left
    // (and no link read left for canonicalize), each operation charges ONLY its
    // own cap on both Linux and macOS.
    let mut caps = FsCaps::new(10, 10, 0, 10, 10);
    let target = resolver
        .read_link(
            root.join("link").as_os_str().as_bytes(),
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("readlink needs no stat");
    assert_eq!(target, root.join("file").as_os_str().as_bytes());
    assert_eq!(caps.words_left(), FsCaps::new(10, 10, 0, 9, 10));

    let mut caps = FsCaps::new(10, 10, 0, 0, 10);
    let canon = resolver
        .canonicalize(
            root.join("link").as_os_str().as_bytes(),
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("canonicalize consumes only Canonicalizations on Unix");
    assert_eq!(canon, root.join("file").as_os_str().as_bytes());
    // Review round 9, finding 1: neither Linux `/proc/self/fd/N` nor the
    // macOS fallback consumes `LinkReads` or `Stats`; `Canonicalizations`
    // bounds the call uniformly on both platforms.
    assert_eq!(caps.words_left(), FsCaps::new(10, 10, 0, 0, 9));
    assert_eq!(
        resolver.canonicalize(
            root.join("file").as_os_str().as_bytes(),
            &mut FsCaps::new(10, 10, 10, 10, 0),
            &mut ComputeBudget::with_default_limits(),
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::Canonicalizations
        }))
    );

    // A non-link is still told apart from a link, without a metadata call.
    assert_eq!(
        resolver.read_link(
            root.join("file").as_os_str().as_bytes(),
            &mut FsCaps::new(10, 10, 0, 10, 10),
            &mut ComputeBudget::with_default_limits(),
        ),
        Err(ResolveError::Io(FsIoError::NotASymlink))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn round3_r2f5_canonicalize_charges_its_expanded_output_before_allocating() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    // Review round 2, finding 5: a short directory link leads to a much
    // longer real path; the final component is not a link.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let long_dir = root.join("l".repeat(200));
    std::fs::create_dir(&long_dir).unwrap();
    std::fs::write(long_dir.join("file"), b"x").unwrap();
    symlink(&long_dir, root.join("short")).unwrap();
    let input = root.join("short/file");
    let input = input.as_os_str().as_bytes();
    let output = long_dir.join("file");
    let output = output.as_os_str().as_bytes();
    assert!(output.len() > input.len() + 150);
    let resolver = FsResolver::new();

    // An allocation budget that covers the input but not the output fails
    // before the output is allocated.
    let mut small = ComputeBudget::new(1_000_000, input.len() + 8);
    assert_eq!(
        resolver.canonicalize(input, &mut FsCaps::with_default_limits(), &mut small),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );
    // The output is charged at its exact size.
    let mut exact = ComputeBudget::new(1_000_000, output.len());
    assert_eq!(
        resolver.canonicalize(input, &mut FsCaps::with_default_limits(), &mut exact),
        Ok(output.to_vec())
    );
    assert_eq!(exact.remaining_alloc_bytes(), 0);
}

#[test]
fn round3_r2f6_combining_marks_with_decompositions_are_unlisted_equivalences() {
    // Review round 2, finding 6: U+0341 is canonically U+0301 and U+0344 is
    // U+0308 U+0301, so these spellings are equivalent under NFD: Unread.
    let mut fs = FakeFs::new();
    fs.mkdir_all("/h/u/e\u{0341}/atrium".as_bytes());
    fs.add_file("/h/u/\u{00E9}/atrium/db".as_bytes());
    fs.mkdir_all("/h/u/u\u{0344}/atrium".as_bytes());
    fs.add_file("/h/u/u\u{0308}\u{0301}/atrium/db".as_bytes());
    fs.add_file("/h/u/\u{4E2D}\u{6587}/notes.txt".as_bytes());
    let build = build_with(
        &fs,
        &[
            "/h/u/e\u{0341}/atrium".as_bytes(),
            "/h/u/u\u{0344}/atrium".as_bytes(),
        ],
        &[],
    );
    for path in [
        "/h/u/\u{00E9}/atrium/db",
        "/h/u/u\u{0308}\u{0301}/atrium/db",
    ] {
        let t = literal(path.as_bytes(), AccessMode::Read, &fs);
        assert!(
            matches!(
                check_target(&t, &build, &mut ComputeBudget::with_default_limits())
                    .unwrap()
                    .outcome,
                PartOutcome::Unread(UnreadReason::UnlistedNameEquivalence { .. })
            ),
            "{path:?}"
        );
    }
    // An uncovered scalar never makes a name equivalent to an ASCII one:
    // a CJK folder in home is Clear.
    let cjk = literal(
        "/h/u/\u{4E2D}\u{6587}/notes.txt".as_bytes(),
        AccessMode::Read,
        &fs,
    );
    assert_eq!(
        check_target(&cjk, &build, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::Clear
    );
}

#[test]
fn round3_r2f7_nested_unclosed_brackets_parse_linearly() {
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/proj");
    let source = PartId::Operand {
        unit: UnitIndex(0),
        argv_index: 1,
    };
    // Review round 2, finding 7: `[[:digit:]` repeated 2,048 times (20,480
    // bytes) took 16.8 million closing-bracket steps; plus two neighbours.
    for (unit_text, repeat) in [
        (b"[[:digit:]".as_slice(), 2_048usize),
        (b"[[[:alpha:]".as_slice(), 2_048),
        (b"[[:".as_slice(), 6_000),
        (b"[a[:x".as_slice(), 4_000),
    ] {
        let mut raw = b"proj/".to_vec();
        for _ in 0..repeat {
            raw.extend_from_slice(unit_text);
        }
        let mut budget = ComputeBudget::with_default_limits();
        let start = budget.remaining_units();
        expand_shell_glob(
            &unquoted(&raw),
            CWD,
            HOME,
            source.clone(),
            AccessMode::Read,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut budget,
        )
        .expect("must not exhaust the default budget");
        let spent = start - budget.remaining_units();
        assert!(
            spent < 40 * raw.len() as u64,
            "{:?}: expected linear work, spent {spent} on {} bytes",
            String::from_utf8_lossy(unit_text),
            raw.len()
        );
    }
}

#[test]
fn round3_r2f8_listed_fold_is_string_lowercase_with_final_sigma() {
    let mut budget = ComputeBudget::with_default_limits();
    assert_eq!(
        fold_listed_component("\u{039F}\u{03A3}".as_bytes(), FoldRules::REV4, &mut budget).unwrap(),
        "\u{03BF}\u{03C2}".as_bytes()
    );
    assert_eq!(
        fold_path_listed(
            "/h/u/\u{039F}\u{03A3}/atrium/db".as_bytes(),
            FoldRules::REV4,
            &mut budget
        )
        .unwrap(),
        "/h/u/\u{03BF}\u{03C2}/atrium/db".as_bytes()
    );
    // `dev`'s substitutions still apply after lowercasing (long s, Kelvin).
    assert_eq!(
        fold_listed_component(
            "\u{017F}SH\u{212A}".as_bytes(),
            FoldRules::REV4,
            &mut budget
        )
        .unwrap(),
        b"sshk"
    );

    // Review round 2, finding 8: Atrium data at `ος`, a distinct `ΟΣ` folder
    // on a case-sensitive volume: a listed-fold hard-deny hit.
    let mut fs = FakeFs::new();
    fs.mkdir_all("/h/u/\u{03BF}\u{03C2}/atrium".as_bytes());
    fs.add_file("/h/u/\u{039F}\u{03A3}/atrium/db".as_bytes());
    let build = build_with(&fs, &["/h/u/\u{03BF}\u{03C2}/atrium".as_bytes()], &[]);
    let t = literal(
        "/h/u/\u{039F}\u{03A3}/atrium/db".as_bytes(),
        AccessMode::Read,
        &fs,
    );
    assert!(matches!(
        check_target(&t, &build, &mut budget).unwrap().outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));
}

#[test]
fn round3_r2f9_existing_lowercase_browser_root_does_not_hide_fold_siblings() {
    // Review round 2, finding 9.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/library/application support/google/chrome");
    fs.add_file(b"/h/u/library/APPLICATION SUPPORT/google/chrome/Cookies");
    let build = default_build(&fs);
    let root = literal(b"~/library", AccessMode::Read, &fs);
    let filter = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let res = check_recursive_root(
        &root,
        LinkPolicy::default(),
        &[filter],
        &build,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "S8 must find the APPLICATION SUPPORT spelling, got {:?}",
        res.outcomes
    );
}

#[test]
fn round3_neighbour_paths_spelled_through_protected_folders_keep_their_hit() {
    // Neighbour of round-1 finding 8: a link inside a protected folder that
    // leads out of it, placed past the builder's walk cap so its own identity
    // (and its target's) is not collected. The path as spelled names the
    // protected folder, and resolution keeps that folder's identity (§5).
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/ordinary");
    fs.add_file(b"/tmp/ordinary2");
    for i in 0..(limits::WALK_MAX_ENTRIES + 4) {
        fs.add_file(format!("/h/u/.gnupg/f{i:05}").as_bytes());
        fs.add_file(format!("/h/u/.config/atrium/f{i:05}").as_bytes());
    }
    fs.add_symlink(b"/h/u/.gnupg/zz_link", b"/tmp/ordinary");
    fs.add_symlink(b"/h/u/.config/atrium/zz_link", b"/tmp/ordinary2");
    fs.add_symlink(b"/h/u/proj/chain", b"/h/u/.gnupg/zz_link");
    let build = default_build(&fs);
    let prot = &build;

    for p in ["~/.gnupg/zz_link", "proj/chain"] {
        let r = subject(p, AccessMode::Read, prot, &fs);
        assert!(
            has_hard_deny(&r.outcomes, "credential-read"),
            "{p}: {:?}",
            r.outcomes
        );
    }
    let w = subject("~/.config/atrium/zz_link", AccessMode::Write, prot, &fs);
    assert!(
        has_hard_deny(&w.outcomes, "atrium-self"),
        "{:?}",
        w.outcomes
    );
    let r = subject("~/.config/atrium/zz_link", AccessMode::Read, prot, &fs);
    assert!(!has_any_hard_deny(&r.outcomes), "{:?}", r.outcomes);
    // The links' targets, named directly: D-145 rules 2-3. Link targets are
    // recorded only for `~/.ssh` members, and the member walk's cutoff is
    // not a gap, so a direct read of the external target is Clear, as on
    // `dev` (not a hit, not Unread).
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);
    for (p, access) in [
        ("/tmp/ordinary", AccessMode::Read),
        ("/tmp/ordinary2", AccessMode::Write),
    ] {
        let r = subject(p, access, prot, &fs);
        assert!(all_clear(&r.outcomes), "{p}: {:?}", r.outcomes);
    }
}

#[test]
fn round3_neighbour_hard_links_to_tree_members_and_folded_abs_paths() {
    let mut fs = FakeFs::new();
    // Credential-tree member and store-tree member (members are now walked).
    fs.add_file(b"/h/u/.gnupg/private-keys-v1.d/k.key");
    fs.add_hard_link(b"/h/u/.gnupg/private-keys-v1.d/k.key", b"/h/u/proj/gk");
    fs.add_file(b"/h/u/.aws/sso/cache/tok.json");
    fs.add_hard_link(b"/h/u/.aws/sso/cache/tok.json", b"/h/u/proj/tok");
    // Atrium data outside home configured as `/opt/atrium`, present only
    // as `/OPT/atrium` on this case-sensitive volume.
    fs.add_file(b"/OPT/atrium/db");
    fs.add_hard_link(b"/OPT/atrium/db", b"/h/u/proj/db_alias");
    let build = build_with(&fs, &[b"/opt/atrium"], &[]);
    assert!(build.identity_gaps.is_empty(), "{:?}", build.identity_gaps);
    let prot = &build;

    assert!(has_hard_deny(
        &subject("proj/gk", AccessMode::Read, prot, &fs).outcomes,
        "credential-read"
    ));
    let tok = subject("proj/tok", AccessMode::Read, prot, &fs);
    assert!(has_store_hit(&tok.outcomes) && !has_any_hard_deny(&tok.outcomes));
    assert!(has_hard_deny(
        &subject("proj/db_alias", AccessMode::Read, prot, &fs).outcomes,
        "atrium-self"
    ));
}

#[test]
fn round3_neighbour_written_recursive_root_checks_write_only_identities() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/config");
    fs.add_hard_link(b"/h/u/.ssh/config", b"/h/u/proj/cfg_alias");
    let build = default_build(&fs);
    let run = |access| {
        let root = literal(b"proj", access, &fs);
        check_recursive_root(
            &root,
            LinkPolicy::default(),
            &[],
            &build,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap()
    };
    let written = run(AccessMode::Write);
    assert!(
        has_hard_deny(&written.outcomes, "credential-read"),
        "{:?}",
        written.outcomes
    );
    let read = run(AccessMode::Read);
    assert!(!has_any_hard_deny(&read.outcomes), "{:?}", read.outcomes);
    assert!(read.multiply_linked_file);
}

#[test]
fn round3_neighbour_hard_link_walk_reports_unreadable_folders() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/proj/closed/secret");
    fs.set_dir_unreadable(b"/h/u/proj/closed", FsIoError::PermissionDenied);
    let build = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let res = check_recursive_root(
        &root,
        LinkPolicy::default(),
        &[],
        &build,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::UnresolvablePath { .. }
        )),
        "an unreadable folder is not the local cutoff: {:?}",
        res.outcomes
    );
}

#[test]
fn round3_neighbour_ask_tree_prefix_rule_stays_linear() {
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.aws/sso/cache");
    let build = default_build(&fs);
    let mut pattern = "a/".repeat(5_000);
    pattern.push('x');
    let mut budget = ComputeBudget::with_default_limits();
    let start = budget.remaining_units();
    // Before round 3 this built one matcher per `/` (5,000 of them, each
    // charged at its length) and ran out of the default budget.
    let res = resolve_subject_paths(
        &["~".to_string()],
        Some(&pattern),
        true,
        AccessMode::Read,
        &build,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    )
    .expect("fits default budget");
    assert!(!budget.is_exhausted());
    assert!(
        !res.outcomes
            .iter()
            .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    );
    let spent = start - budget.remaining_units();
    assert!(spent < 4_000_000, "spent {spent}");
}

// ---------------------------------------------------------------------------
// 7. Rework Round 4 regressions (review round 3, CR-P2-2 / D-144)
// ---------------------------------------------------------------------------

fn read_outcome(path: &[u8], prot: &ProtectedSet, fs: &dyn PathResolver) -> PartOutcome {
    let t = literal(path, AccessMode::Read, fs);
    check_target(&t, prot, &mut ComputeBudget::with_default_limits())
        .unwrap()
        .outcome
}

#[test]
fn round4_f1_browser_profile_reached_through_a_link_is_collected() {
    // Review round 3, finding 1.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/profile/Cookies");
    fs.add_file(b"/tmp/profile/Preferences");
    fs.mkdir_all(b"/h/u/.config/google-chrome");
    fs.add_symlink(b"/h/u/.config/google-chrome/Default", b"/tmp/profile");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);

    // The protected spelling, through the linked profile: a hit by the
    // identity collected below the link (§5).
    assert!(matches!(
        read_outcome(b"~/.config/google-chrome/Default/Cookies", &prot, &fs),
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));
    let r = subject(
        "~/.config/google-chrome/Default/Cookies",
        AccessMode::Read,
        &prot,
        &fs,
    );
    assert!(has_hard_deny(&r.outcomes, "credential-read"));
    // An ordinary profile file stays ordinary.
    assert_eq!(
        read_outcome(b"~/.config/google-chrome/Default/Preferences", &prot, &fs),
        PartOutcome::Clear
    );
}

#[test]
fn round5_d145_unlistable_tree_root_is_a_gap_through_it() {
    // Review round 3, finding 2, under D-145: `.gnupg` is searchable but not
    // listable, so the root cannot be listed: a gap through the root (rule
    // 4). The external target of a link inside the tree is not recorded even
    // by a complete walk (rule 3), so its direct read is Clear, as on `dev`.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/token");
    fs.add_symlink(b"/h/u/.gnupg/key", b"/tmp/token");
    fs.set_dir_read_error(b"/h/u/.gnupg", FsIoError::PermissionDenied);
    fs.add_file(b"/h/u/proj/a");
    fs.add_hard_link(b"/h/u/proj/a", b"/h/u/proj/b");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.iter().any(|g| !g.write_only
        && matches!(g.scope, GapScope::Through(_))
        && matches!(g.reason, UnreadReason::UnresolvablePath { .. })));
    assert!(
        !prot
            .identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget)
    );

    assert_eq!(read_outcome(b"/tmp/token", &prot, &fs), PartOutcome::Clear);
    // The protected spelling stays an exact hit (the root's identity).
    assert!(matches!(
        read_outcome(b"~/.gnupg/key", &prot, &fs),
        PartOutcome::HardDenyHit(_)
    ));
    // A multiply-linked file could be an uncollected member: Unread.
    assert!(matches!(
        read_outcome(b"proj/b", &prot, &fs),
        PartOutcome::Unread(UnreadReason::UnresolvablePath { .. })
    ));
}

#[test]
fn round4_f3_cached_listing_failure_is_recorded_for_every_access_scope() {
    // Review round 3, finding 3: the write-protected Atrium path and the
    // read-sensitive store discovery both list `.azure` (and fail), one
    // reusing the other's cached failure. Under D-145 rule 4 an unreadable
    // folder on the path to a root may hide fold spellings whose identity is
    // unknown, so each consumer records an `AnyTarget` gap in its own access
    // scope. Since M1-52 round 23 (D-217) the stores are listed first, so
    // their read gap is recorded first and subsumes the Atrium path's
    // write-only one (`Collector::gap`): writes are covered either way.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/token");
    fs.mkdir_all(b"/h/u/.azure/atrium");
    fs.add_symlink(b"/h/u/.azure/msal_token_cache.json", b"/tmp/token");
    fs.set_dir_read_error(b"/h/u/.azure", FsIoError::PermissionDenied);
    let prot = build_with(&fs, &[], &[b"/h/u/.azure/atrium"]);
    assert!(
        prot.identity_gaps
            .iter()
            .any(|g| !g.write_only && g.scope == GapScope::AnyTarget)
    );
    assert!(matches!(
        read_outcome(b"/tmp/token", &prot, &fs),
        PartOutcome::Unread(UnreadReason::UnresolvablePath { .. })
    ));
}

#[test]
fn round4_f4_fold_variants_of_home_components_are_discovered() {
    // Review round 3, finding 4: home is `/h/u`; a distinct `/H/U` exists.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u");
    fs.add_file(b"/tmp/token");
    fs.add_file(b"/tmp/db2");
    fs.add_symlink(b"/H/U/.aws/credentials", b"/tmp/token");
    fs.mkdir_all(b"/h/u/.local/share/atrium");
    fs.add_symlink(b"/H/U/.local/share/atrium/db", b"/tmp/db2");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);

    assert!(matches!(
        read_outcome(b"/H/U/.aws/credentials", &prot, &fs),
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));
    assert!(matches!(
        read_outcome(b"/H/U/.local/share/atrium/db", &prot, &fs),
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("atrium-self")
    ));
}

#[test]
fn round4_f6_error_path_copies_are_charged_before_allocating() {
    // Review round 3, finding 6: enough compute, no allocation budget.
    let fs = FakeFs::new();
    let mut budget = ComputeBudget::new(1_000_000, 0);
    let err = resolve_literal(
        b"x\0",
        CWD,
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    )
    .unwrap_err();
    assert_eq!(err.reason, ExhaustReason::AllocationBudget);

    let mut word = unquoted(b"x");
    word.push(0, ByteProvenance::Unquoted);
    word.push(b'*', ByteProvenance::Unquoted);
    let mut budget = ComputeBudget::new(1_000_000, 0);
    let err = expand_shell_glob(
        &word,
        CWD,
        HOME,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    )
    .unwrap_err();
    assert_eq!(err.reason, ExhaustReason::AllocationBudget);
}

#[test]
fn round4_f7_too_large_survives_an_exhausted_budget() {
    // Review round 3, finding 7: §1 puts TooLarge above Exhausted.
    let fs = FakeFs::new();
    let prot = default_build(&fs);
    let paths: Vec<String> = (0..=limits::MAX_USES).map(|i| format!("f{i}")).collect();
    for (units, alloc) in [(1_000_000u64, 0usize), (0, 0)] {
        let res = resolve_subject_paths(
            &paths,
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::new(units, alloc),
        )
        .expect("a structural limit is decided, not lost");
        assert!(
            res.outcomes
                .iter()
                .any(|r| r.outcome == PartOutcome::TooLarge(Cap::Uses)),
            "{:?}",
            res.outcomes
        );
    }

    // Neighbour: a command line whose path operands alone exceed MAX_PATHS.
    let mut argv = vec![unquoted(b"cat")];
    for _ in 0..=limits::MAX_PATHS {
        argv.push(unquoted(b"f"));
    }
    let n = argv.len();
    let u = unit(0, argv, vec![], Separator::Start, None);
    let res = resolve_command_targets(
        &[u],
        &[reader_effects("cat", n)],
        CWD,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::new(0, 0),
    )
    .expect("a structural limit is decided, not lost");
    assert!(
        res.outcomes
            .iter()
            .any(|r| r.outcome == PartOutcome::TooLarge(Cap::Paths))
    );
}

#[test]
fn round4_f8_mv_trigger_is_a_directory_source_not_the_destination() {
    // Review round 3, finding 8: the annex gives derived-destination writers
    // all-`Path`, ReadWrite operands.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/ordinary_file");
    fs.mkdir_all(b"/h/u/ordinary_directory");
    fs.mkdir_all(b"/h/u/source_dir");
    let prot = default_build(&fs);
    let mv_effects = |n: usize| ToolEffects {
        tool_name: Some("mv"),
        subcommand: None,
        roles: std::iter::once(OperandRole::Command)
            .chain(std::iter::repeat_n(OperandRole::Path, n - 1))
            .collect(),
        operand_access: std::iter::once(AccessMode::Read)
            .chain(std::iter::repeat_n(AccessMode::ReadWrite, n - 1))
            .collect(),
        writes: true,
        derived_destinations: DerivedDestinations::WhenSourceIsDir,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let derived = |argv: &[&[u8]]| {
        let words: Vec<Word> = argv.iter().map(|w| unquoted(w)).collect();
        let n = words.len();
        let res = resolve_command_targets(
            &[unit(0, words, vec![], Separator::Start, None)],
            &[mv_effects(n)],
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        has_unread(&res.outcomes, |r| {
            matches!(r, UnreadReason::DerivedDestinations { .. })
        })
    };
    // A file moved into a directory: no directory source, no derived destinations.
    assert!(!derived(&[b"mv", b"ordinary_file", b"ordinary_directory"]));
    // A directory moved: derived destinations, the writer is Unread (§5).
    assert!(derived(&[b"mv", b"source_dir", b"ordinary_directory"]));
    // `-t DIR` names the destination first: every operand may be a source.
    assert!(derived(&[
        b"mv",
        b"-t",
        b"ordinary_directory",
        b"ordinary_file"
    ]));
}

#[test]
fn round4_cr_p2_2_gaps_reach_standalone_checks_and_recursive_walks() {
    // CR-P2-2 failing case 2: a filter-selected link, checked inside the
    // recursive walk, into a browser root with a gap. Under D-145 a walk cap
    // is no longer a gap, so the root here cannot be listed (rule 4).
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.config/google-chrome/Default/x.toml");
    fs.add_symlink(
        b"/h/u/proj/l.toml",
        b"/h/u/.config/google-chrome/Default/x.toml",
    );
    fs.set_dir_read_error(b"/h/u/.config/google-chrome", FsIoError::PermissionDenied);
    let prot = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let filter = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.toml"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let res = check_recursive_root(
        &root,
        LinkPolicy::default(),
        &[filter],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_any_hard_deny(&res.outcomes));
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::UnresolvablePath { .. }
        )),
        "{:?}",
        res.outcomes
    );
    // (Failing case 1, a write through a hard link past the member walk's cap,
    // is Clear with the multiply-linked Ask under D-145 rule 2:
    // `round5_d145_member_walk_cutoff_is_clear_and_still_asks_by_its_link_count`.)
}

#[test]
fn round4_neighbour_protected_folder_reached_through_a_link_is_walked() {
    // A credential-tree folder that is a link: walked like the folder, so its
    // members (and the linked folder) are protected under any name.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/gsub/k");
    fs.mkdir_all(b"/h/u/.gnupg");
    fs.add_symlink(b"/h/u/.gnupg/sub", b"/tmp/gsub");
    fs.add_hard_link(b"/tmp/gsub/k", b"/h/u/proj/k_alias");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);
    for p in [&b"~/.gnupg/sub/k"[..], b"/tmp/gsub/k", b"proj/k_alias"] {
        assert!(
            matches!(read_outcome(p, &prot, &fs), PartOutcome::HardDenyHit(_)),
            "{}",
            String::from_utf8_lossy(p)
        );
    }
}

// ---------------------------------------------------------------------------
// 8. Rework Round 6 regressions (review round 4, D-147)
// ---------------------------------------------------------------------------

#[test]
fn round6_f1_protected_names_on_the_written_spelling_below_aliased_roots() {
    // Review 4, finding 1 / D-147: as on `dev` (`Sensitive::hit` over the
    // lexical spelling), a protected name stays a hit when its root is a link,
    // even when the name does not exist yet.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/profile");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    fs.mkdir_all(b"/tmp/keys");
    fs.add_symlink(b"/h/u/.ssh", b"/tmp/keys");
    let prot = default_build(&fs);

    // File-tool paths.
    for p in ["~/.config/google-chrome/Cookies", "~/.ssh/id_rsa"] {
        let r = subject(p, AccessMode::Read, &prot, &fs);
        assert!(
            has_hard_deny(&r.outcomes, "credential-read"),
            "{p}: {:?}",
            r.outcomes
        );
    }
    // dev's exceptions stay: a public `.ssh` name, a readable `config`.
    for p in ["~/.ssh/id_rsa.pub", "~/.ssh/config"] {
        let r = subject(p, AccessMode::Read, &prot, &fs);
        assert!(!has_any_hard_deny(&r.outcomes), "{p}: {:?}", r.outcomes);
    }
    assert!(has_hard_deny(
        &subject("~/.ssh/config", AccessMode::Write, &prot, &fs).outcomes,
        "credential-read"
    ));

    // Command operands, a path relative to a `cd` into the aliased root (the
    // written working directory), and a redirect. The redirect's writer comes
    // last: a `cd` after a possible writer makes the cwd unknown (§5).
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let units = [
        unit(
            0,
            vec![
                unquoted(b"cat"),
                unquoted(b"~/.config/google-chrome/Cookies"),
            ],
            vec![],
            Separator::Start,
            None,
        ),
        unit(
            1,
            vec![unquoted(b"cd"), unquoted(b"~/.config/google-chrome")],
            vec![],
            Separator::Semi,
            None,
        ),
        unit(
            2,
            vec![unquoted(b"cat"), unquoted(b"Cookies")],
            vec![],
            Separator::Semi,
            None,
        ),
        unit(
            3,
            vec![unquoted(b"echo"), unquoted(b"x")],
            vec![ModelRedirect::Write {
                target: unquoted(b"~/.ssh/id_ed25519"),
            }],
            Separator::Semi,
            None,
        ),
    ];
    let res = resolve_command_targets(
        &units,
        &[
            reader_effects("cat", 2),
            cd_eff,
            reader_effects("cat", 2),
            reader_effects("echo", 2),
        ],
        CWD,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    for part in [
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        PartId::Operand {
            unit: UnitIndex(2),
            argv_index: 1,
        },
        PartId::Redirect {
            unit: UnitIndex(3),
            redirect_index: 0,
        },
    ] {
        assert!(
            res.outcomes
                .iter()
                .any(|r| r.part == part && matches!(r.outcome, PartOutcome::HardDenyHit(_))),
            "{part:?}: {:?}",
            res.outcomes
        );
    }
}

#[test]
fn round6_f1_glob_matches_are_checked_on_their_written_spelling() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/profile/Cookies");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let res = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b"~/.config/google-chrome/Cook*")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        CWD,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round6_f2_s8_walks_linked_browser_profile_folders() {
    // Review 4, finding 2: `rg -g '*.rs' x ~/.config/google-chrome` with a
    // linked `Default` profile holding `Cookies`: S8 is HardDeny whatever the
    // filter (§5, D-145 keeps walking linked folders).
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/profile/Cookies");
    fs.mkdir_all(b"/h/u/.config/google-chrome");
    fs.add_symlink(b"/h/u/.config/google-chrome/Default", b"/tmp/profile");
    let prot = default_build(&fs);
    let root = literal(b"~/.config/google-chrome", AccessMode::Read, &fs);
    let filter = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let res = check_recursive_root(
        &root,
        LinkPolicy::default(),
        &[filter],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // A link cycle inside the profile ends.
    fs.add_symlink(b"/tmp/profile/loop", b"/h/u/.config/google-chrome");
    let prot = default_build(&fs);
    let res = check_recursive_root(
        &literal(b"~/.config/google-chrome", AccessMode::Read, &fs),
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&res.outcomes, "credential-read"));
}

#[test]
fn round6_f3_root_link_with_unknown_referent_is_any_target() {
    // Review 4, finding 3: the link's own identity does not establish its
    // referent's, so the gap is AnyTarget (D-145 rule 4). Here the referent
    // cannot be stat'ed.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/token");
    fs.add_symlink(b"/h/u/.azure/msal_token_cache.json", b"/tmp/token");
    fs.set_stat_error(b"/tmp/token", FsIoError::PermissionDenied);
    fs.add_file(b"/h/u/proj/readme");
    let prot = default_build(&fs);
    assert!(
        prot.identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget && !g.write_only),
        "{:?}",
        prot.identity_gaps
    );
    assert!(
        !prot
            .identity_gaps
            .iter()
            .any(|g| matches!(g.scope, GapScope::Through(_)))
    );
    assert!(matches!(
        read_outcome(b"proj/readme", &prot, &fs),
        PartOutcome::Unread(UnreadReason::UnresolvablePath { .. })
    ));
}

#[test]
fn round6_f4_named_store_root_after_many_siblings_is_found() {
    // Review 4, finding 4: 4,096 earlier ordinary files, then the named root.
    let mut fs = FakeFs::new();
    for i in 0..limits::WALK_MAX_ENTRIES {
        fs.add_file(format!("/h/u/.azure/a{i:05}").as_bytes());
    }
    fs.add_file(b"/tmp/token");
    fs.add_symlink(b"/h/u/.azure/msal_token_cache.json", b"/tmp/token");
    let prot = default_build(&fs);
    // The protected spelling: a Store hit (by name, and by the root's identity).
    let r = subject(
        "~/.azure/msal_token_cache.json",
        AccessMode::Read,
        &prot,
        &fs,
    );
    assert!(has_store_hit(&r.outcomes), "{:?}", r.outcomes);
    assert!(matches!(
        read_outcome(b"~/.azure/msal_token_cache.json", &prot, &fs),
        PartOutcome::StoreHit(_)
    ));
}

#[test]
fn round6_f5_subject_resolution_charges_before_allocating() {
    // Review 4, finding 5.
    let fs = FakeFs::new();
    let prot = default_build(&fs);
    let mut budget = ComputeBudget::new(1, 0);
    let res = resolve_subject_paths(
        &[],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    )
    .expect("nothing to resolve, nothing to allocate");
    assert!(res.outcomes.is_empty());
    assert_eq!(budget.remaining_alloc_bytes(), 0);
    assert!(!budget.is_exhausted());

    // A relative filter's buffers are charged before they are built.
    let mut budget = ComputeBudget::new(1_000_000, 7);
    let err = resolve_subject_paths(
        &[],
        Some("*.rs"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    )
    .unwrap_err();
    assert_eq!(err.reason, ExhaustReason::AllocationBudget);
}

#[test]
fn round6_f6_mv_of_a_link_to_a_directory_moves_the_link() {
    // Review 4, finding 6: `mv` moves the link itself, which is not a
    // directory, so there are no derived destinations.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/directory");
    fs.add_symlink(b"/h/u/link", b"/h/u/directory");
    fs.mkdir_all(b"/h/u/destination");
    let prot = default_build(&fs);
    let eff = ToolEffects {
        tool_name: Some("mv"),
        subcommand: None,
        roles: vec![OperandRole::Command, OperandRole::Path, OperandRole::Path],
        operand_access: vec![
            AccessMode::Read,
            AccessMode::ReadWrite,
            AccessMode::ReadWrite,
        ],
        writes: true,
        derived_destinations: DerivedDestinations::WhenSourceIsDir,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let run = |src: &[u8]| {
        let res = resolve_command_targets(
            &[unit(
                0,
                vec![unquoted(b"mv"), unquoted(src), unquoted(b"destination")],
                vec![],
                Separator::Start,
                None,
            )],
            std::slice::from_ref(&eff),
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        has_unread(&res.outcomes, |r| {
            matches!(r, UnreadReason::DerivedDestinations { .. })
        })
    };
    assert!(!run(b"link"));
    assert!(run(b"directory"));
}

// ---------------------------------------------------------------------------
// 9. Rework Round 7 regressions (review round 5, D-149, D-151)
// ---------------------------------------------------------------------------

#[test]
fn round7_cr_p2_3_standalone_checks_name_the_written_spelling() {
    // CR-P2-3 / D-149 case 1: `resolve_literal` + `check_target` of a
    // protected name below a browser root that is a link (to an empty folder).
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/profile");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let t = literal(b"~/.config/google-chrome/Cookies", AccessMode::Read, &fs);
    assert_eq!(
        t.written.as_deref(),
        Some(&b"/h/u/.config/google-chrome/Cookies"[..])
    );
    assert!(matches!(
        check_target(&t, &prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));

    // Case 2: the standalone `check_recursive_root` on a written root that
    // is a link: S8 names the root by its written spelling (on the real root).
    fs.add_file(b"/tmp/profile/Cookies");
    let prot = default_build(&fs);
    let root = literal(b"~/.config/google-chrome", AccessMode::Read, &fs);
    let res = check_recursive_root(
        &root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round7_f1_unread_recursive_root_keeps_its_written_name_hit() {
    // Review 5, finding 1: `~/.gnupg` cannot be traversed, so the root is
    // Unread; its written name is still a hit, kept beside the reason (§1).
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.gnupg/key");
    fs.set_dir_unreadable(b"/h/u/.gnupg", FsIoError::PermissionDenied);
    let prot = default_build(&fs);
    let res = resolve_subject_paths(
        &["~/.gnupg/key".to_string()],
        None,
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
    assert!(has_unread(&res.outcomes, |r| matches!(
        r,
        UnreadReason::UnresolvablePath { .. }
    )));
}

#[test]
fn round7_f2_followed_link_through_an_aliased_browser_root_reaches_it() {
    // Review 5, finding 2: `rg -L token proj` with
    // `proj/p -> ~/.config/google-chrome -> /tmp/profile` (dev's
    // `links_below` on canonical roots: the link reaches the browser root).
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/profile/Cookies");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    fs.add_symlink(b"/h/u/proj/p", b"/h/u/.config/google-chrome");
    let prot = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    let res = check_recursive_root(
        &root,
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // With a filter, the reached link is an over-approximation: Unread.
    let filter = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let filtered = check_recursive_root(
        &root,
        follow,
        &[filter],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&filtered.outcomes),
        "{:?}",
        filtered.outcomes
    );
    assert!(has_unread(&filtered.outcomes, |r| matches!(
        r,
        UnreadReason::FollowedLinkUnderFilter { .. }
    )));
}

#[test]
fn round7_alias_rule_names_paths_below_an_aliased_root() {
    // dev's `alias_fix`: a path below the canonical folder of a protected
    // root that is a link is named on the root's spelling, so an absent
    // browser file read through the real folder is a hit, a public `.ssh`
    // name is not, and a search rooted at the real folder is S8.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/profile/Cookies");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    fs.mkdir_all(b"/tmp/keys");
    fs.add_symlink(b"/h/u/.ssh", b"/tmp/keys");
    let prot = default_build(&fs);
    for p in ["/tmp/profile/Login Data", "/tmp/keys/id_rsa"] {
        let r = subject(p, AccessMode::Read, &prot, &fs);
        assert!(
            has_hard_deny(&r.outcomes, "credential-read"),
            "{p}: {:?}",
            r.outcomes
        );
    }
    let pubkey = subject("/tmp/keys/id_rsa.pub", AccessMode::Read, &prot, &fs);
    assert!(
        !has_any_hard_deny(&pubkey.outcomes),
        "{:?}",
        pubkey.outcomes
    );
    let res = resolve_subject_paths(
        &["/tmp/profile".to_string()],
        Some("*.rs"),
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round7_f3_written_spelling_gets_the_unlisted_equivalence_check() {
    // Review 5, finding 3: Atrium data at `/h/u/Café/atrium` (absent); the
    // NFD spelling `Cafe\u{0301}` is a link to an ordinary folder.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/public");
    fs.add_symlink("/h/u/Cafe\u{0301}".as_bytes(), b"/tmp/public");
    let prot = build_with(&fs, &["/h/u/Caf\u{00E9}/atrium".as_bytes()], &[]);
    assert!(matches!(
        read_outcome("/h/u/Cafe\u{0301}/atrium/db".as_bytes(), &prot, &fs),
        PartOutcome::Unread(UnreadReason::UnlistedNameEquivalence { .. })
    ));
}

#[test]
fn round7_f4_globbed_mv_source_is_typed_by_the_expanded_entry() {
    // Review 5, finding 4: `mv link/../src* dest`, with `link -> /x/sub`:
    // expansion selects the directory `/x/srcdir`; the lexical spelling
    // `/h/u/srcdir` is an ordinary file and must not decide the type.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/x/sub");
    fs.mkdir_all(b"/x/srcdir");
    fs.add_symlink(b"/h/u/link", b"/x/sub");
    fs.add_file(b"/h/u/srcdir");
    fs.mkdir_all(b"/h/u/dest");
    let prot = default_build(&fs);
    let eff = ToolEffects {
        tool_name: Some("mv"),
        subcommand: None,
        roles: vec![OperandRole::Command, OperandRole::Path, OperandRole::Path],
        operand_access: vec![
            AccessMode::Read,
            AccessMode::ReadWrite,
            AccessMode::ReadWrite,
        ],
        writes: true,
        derived_destinations: DerivedDestinations::WhenSourceIsDir,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let res = resolve_command_targets(
        &[unit(
            0,
            vec![
                unquoted(b"mv"),
                unquoted(b"link/../src*"),
                unquoted(b"dest"),
            ],
            vec![],
            Separator::Start,
            None,
        )],
        &[eff],
        CWD,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::DerivedDestinations { .. }
        )),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round7_f5_initial_cwd_copies_are_charged() {
    // Review 5, finding 5: the working-directory state holds two copies of
    // a five-byte cwd; an allocation budget of five cannot cover them.
    let fs = FakeFs::new();
    let prot = default_build(&fs);
    let err = resolve_command_targets(
        &[],
        &[],
        b"/proj",
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::new(100, 5),
    )
    .unwrap_err();
    assert_eq!(err.reason, ExhaustReason::AllocationBudget);
}

#[test]
fn round7_f6_recursive_filter_entry_keeps_store_hit_beside_gap() {
    // Review 5, finding 6: an unlistable `~/.ssh` gives an AnyTarget gap; the
    // selected entry `proj/x.token -> ~/.pypirc` keeps its Store hit beside
    // the gap's Unread (§1).
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.pypirc");
    fs.add_symlink(b"/h/u/proj/x.token", b"/h/u/.pypirc");
    fs.mkdir_all(b"/h/u/.ssh");
    fs.set_dir_read_error(b"/h/u/.ssh", FsIoError::PermissionDenied);
    let prot = default_build(&fs);
    assert!(
        prot.identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget)
    );
    let res = resolve_subject_paths(
        &["proj".to_string()],
        Some("*.token"),
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        res.outcomes
            .iter()
            .any(|r| r.part == PartId::Filter { unit: None }
                && matches!(r.outcome, PartOutcome::StoreHit(_))),
        "{:?}",
        res.outcomes
    );
    assert!(
        res.outcomes
            .iter()
            .any(|r| r.part == PartId::Filter { unit: None }
                && matches!(r.outcome, PartOutcome::Unread(_)))
    );
}

// ---------------------------------------------------------------------------
// 10. Rework Round 8 regressions (review round 6, D-152)
// ---------------------------------------------------------------------------

/// Runs a check under every compute budget from the first one that yields a
/// hard-deny hit up to the one that completes (densely near the first, then
/// sampled), and asserts the hit is never lost: a hit established before the
/// budget runs out stands (§1, §8). `run` returns the records and whether the
/// budget ran out.
fn assert_hit_kept_under_every_budget(mut run: impl FnMut(u64) -> (Vec<PartResult>, bool)) {
    let mut full = 1024u64;
    while run(full).1 {
        assert!(full < 1 << 34, "the check never completes");
        full *= 2;
    }
    assert!(has_any_hard_deny(&run(full).0), "{:?}", run(full).0);
    let (mut lo, mut hi) = (0u64, full);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if has_any_hard_deny(&run(mid).0) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let first = lo;
    let mut n = first;
    while n <= full {
        let (out, _) = run(n);
        assert!(
            has_any_hard_deny(&out),
            "hit lost at budget {n} (first hit at {first}): {out:?}"
        );
        n += if n < first + 4096 { 1 } else { 61 };
    }
}

fn recursive_run(
    root: &crate::policy::model::Target,
    links: LinkPolicy,
    prot: &ProtectedSet,
    fs: &dyn PathResolver,
    n: u64,
) -> (Vec<PartResult>, bool) {
    let mut budget = ComputeBudget::new(n, usize::MAX);
    let res = check_recursive_root(
        root,
        links,
        &[],
        prot,
        fs,
        &mut FsCaps::with_default_limits(),
        &mut budget,
    );
    let ran_out = budget.charge(0).is_err();
    match res {
        Ok(r) => (r.outcomes, ran_out),
        Err(_) => (Vec::new(), true),
    }
}

#[test]
fn round8_f1_written_name_hit_survives_a_later_exhaustion() {
    // Review 6, finding 1: `lnk/../.ssh` with `lnk -> /tmp/pub/sub` is
    // written `~/.ssh` (a hard-deny name, D-147) but is really `/tmp/pub/.ssh`
    // (Clear). Exhaustion after the written check must not discard its hit,
    // in `check_target` and in `check_recursive_root`.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/pub/sub");
    fs.mkdir_all(b"/tmp/pub/.ssh");
    fs.add_file(b"/tmp/pub/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/lnk", b"/tmp/pub/sub");
    let prot = default_build(&fs);

    let file = literal(b"lnk/../.ssh/id_rsa", AccessMode::Read, &fs);
    assert_eq!(file.written.as_deref(), Some(&b"/h/u/.ssh/id_rsa"[..]));
    assert_hit_kept_under_every_budget(|n| {
        let mut budget = ComputeBudget::new(n, usize::MAX);
        let res = check_target(&file, &prot, &mut budget);
        let ran_out = budget.charge(0).is_err();
        match res {
            Ok(r) => (vec![r], ran_out),
            Err(_) => (Vec::new(), true),
        }
    });

    let root = literal(b"lnk/../.ssh", AccessMode::Read, &fs);
    assert_eq!(root.written.as_deref(), Some(&b"/h/u/.ssh"[..]));
    // A file given as the recursive root keeps its written-name hit too.
    assert_hit_kept_under_every_budget(|n| {
        recursive_run(&file, LinkPolicy::default(), &prot, &fs, n)
    });
    assert_hit_kept_under_every_budget(|n| {
        recursive_run(&root, LinkPolicy::default(), &prot, &fs, n)
    });
}

#[test]
fn round8_class_a_followed_link_hit_survives_a_later_exhaustion() {
    // Class (a) in the followed-link walk: `rg -L x proj` with
    // `proj/p -> ~/.ssh/id_rsa`; the link's hit is kept when a later step
    // (the alias table, the S8 check of the link) runs out of budget.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/proj/p", b"/h/u/.ssh/id_rsa");
    let prot = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    assert_hit_kept_under_every_budget(|n| recursive_run(&root, follow, &prot, &fs, n));
}

#[test]
fn round8_f2_alias_table_cut_short_by_a_cap_is_unread() {
    // Review 6, finding 2: `~/.ssh -> /tmp/keys`; reading `/tmp/keys/id_rsa`
    // when the canonicalization cap runs out before `~/.ssh` is established
    // is Unread (a cap in the checking phase, §8), never Clear.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/keys/id_rsa");
    fs.add_symlink(b"/h/u/.ssh", b"/tmp/keys");
    let prot = default_build(&fs);
    for canonicalizations in [0, 1] {
        let res = resolve_subject_paths(
            &["/tmp/keys/id_rsa".to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &fs,
            &mut FsCaps::new(1000, 1000, 1000, 1000, canonicalizations),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(!all_clear(&res.outcomes), "{:?}", res.outcomes);
        assert!(
            has_hard_deny(&res.outcomes, "credential-read")
                || has_unread(&res.outcomes, |r| matches!(
                    r,
                    UnreadReason::WalkCapReached(FsCap::Canonicalizations)
                )),
            "{canonicalizations}: {:?}",
            res.outcomes
        );
    }
}

#[test]
fn round8_f3_alias_spelling_gets_the_unlisted_equivalence_check() {
    // Review 6, finding 3 (as corrected by review 7):
    // `~/.config/google-chrome -> /tmp/profile`. Unicode default case folding
    // keeps dotless `\u{0131}` distinct from `i`, so the alias spelling of
    // `/tmp/profile/log\u{0131}ns.json` is not `logins.json`. The extended
    // check treats `\u{0131}` as an unlisted fold that may reach ASCII and
    // asks: Unread is the conservative answer under §11 item 13 (not a
    // claim of Unicode conformance), never Clear.
    let mut fs = FakeFs::new();
    fs.add_file("/tmp/profile/log\u{0131}ns.json".as_bytes());
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let res = subject(
        "/tmp/profile/log\u{0131}ns.json",
        AccessMode::Read,
        &prot,
        &fs,
    );
    assert!(
        has_any_hard_deny(&res.outcomes)
            || has_unread(&res.outcomes, |r| matches!(
                r,
                UnreadReason::UnlistedNameEquivalence { .. }
            )),
        "{:?}",
        res.outcomes
    );
    assert!(!all_clear(&res.outcomes), "{:?}", res.outcomes);
}

#[test]
fn round8_f4_msal_folder_is_not_a_wholesale_store_root() {
    // Review 6, finding 4: dev's `ask_roots` lists the MSAL entries inside
    // `~/.azure`, not the folder. `rg -L x proj` reaching an ordinary
    // `~/.azure/README` through `proj/readme` is Clear; a link to an MSAL
    // entry is still its Store hit.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.azure/README");
    fs.add_symlink(b"/h/u/proj/readme", b"/h/u/.azure/README");
    let prot = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    let res = check_recursive_root(
        &root,
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_store_hit(&res.outcomes), "{:?}", res.outcomes);
    assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);

    fs.add_file(b"/h/u/.azure/msal_token_cache.json");
    fs.add_symlink(b"/h/u/proj/cache", b"/h/u/.azure/msal_token_cache.json");
    let prot = default_build(&fs);
    let res = check_recursive_root(
        &root,
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_store_hit(&res.outcomes), "{:?}", res.outcomes);
}

#[test]
fn round8_f5_alias_rewrite_charges_the_copied_spelling() {
    // Review 6, finding 5: an Atrium data path spelled with 3,000 bytes is a
    // link to `/s`. Rewriting `/s/x` copies the long spelling, so a compute
    // budget of 3,000 (ample for scanning the two short ancestors) runs out.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/s");
    fs.mkdir_all(b"/h/u");
    let mut long = b"/h/u/".to_vec();
    long.extend(std::iter::repeat_n(b'd', 3000));
    fs.add_symlink(&long, b"/s");
    let prot = build_with(&fs, &[&long], &[]);
    let mut aliases = RootAliases::default();
    let mut caps = FsCaps::with_default_limits();
    aliases
        .roots(
            &prot,
            &fs,
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    let canonical = b"/s/x";
    let mut short = ComputeBudget::new(3000, usize::MAX);
    let err = match aliases.scan(canonical, &prot, &fs, &mut caps, &mut short) {
        Err(e) => e,
        Ok(_) => panic!("the copied spelling must be charged"),
    };
    assert_eq!(err.reason, ExhaustReason::ComputeBudget);
    let scan = aliases
        .scan(
            canonical,
            &prot,
            &fs,
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    let alias = scan.alias.expect("`/s/x` lies below the linked data path");
    assert_eq!(alias.len(), long.len() + 2);
    assert!(scan.unread.is_none());
}

// ---------------------------------------------------------------------------
// 11. Rework Round 9 regressions (review round 7, D-154)
// ---------------------------------------------------------------------------

#[test]
fn round9_f1_protected_root_under_another_name_is_found_by_identity() {
    // Review 7, finding 1: an empty `~/.config/google-chrome` also named
    // `/tmp/profile` (a bind mount: same device and inode, its own canonical
    // spelling). `dev`'s `alias_fix` compares ancestor identities, so
    // `/tmp/profile/Cookies` is `~/.config/google-chrome/Cookies`: a hit.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.config/google-chrome");
    fs.bind_dir(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let r = subject("/tmp/profile/Cookies", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&r.outcomes, "credential-read"),
        "{:?}",
        r.outcomes
    );
    // An ordinary file below the other name stays Clear.
    let notes = subject("/tmp/profile/notes.txt", AccessMode::Read, &prot, &fs);
    assert!(all_clear(&notes.outcomes), "{:?}", notes.outcomes);

    // The same for `~/.ssh` with a second name: a key read through it.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.bind_dir(b"/h/u/.ssh", b"/mnt/keys");
    let prot = default_build(&fs);
    let r = subject("/mnt/keys/id_rsa", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&r.outcomes, "credential-read"),
        "{:?}",
        r.outcomes
    );
}

#[test]
fn round9_f2_filter_probes_see_the_protected_root_alias() {
    // Review 7, finding 2, first case: `~/.azure -> /tmp/cache` (empty).
    // The probes of `msal*` under `/tmp/cache` run on its alias `~/.azure`
    // too: the MSAL store probe is a Store hit (§5).
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/cache");
    fs.add_symlink(b"/h/u/.azure", b"/tmp/cache");
    let prot = default_build(&fs);
    let res = resolve_subject_paths(
        &["/tmp/cache".to_string()],
        Some("msal*"),
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_store_hit(&res.outcomes), "{:?}", res.outcomes);

    // Second case: a recursive search rooted at `~/other`, where both
    // `~/other` and `~/.config/google-chrome` lead to the empty
    // `/tmp/profile`, filtered to `Cookies`: the written spelling comes
    // first, and the browser probe still runs on the alias.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/profile");
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/other", b"/tmp/profile");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let res = resolve_subject_paths(
        &["~/other".to_string()],
        Some("Cookies"),
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round9_f3_alias_found_with_an_incomplete_table_keeps_its_reason() {
    // Review 7, finding 3: `~/.ssh -> /tmp/keys`; reading the public
    // `/tmp/keys/config` when the canonicalization cap runs out on later
    // protected roots (`~/.aws/credentials`, `~/.gnupg` exist). The alias
    // `~/.ssh/config` is found by identity but is no hit, so the table's
    // cap stays Unread (§8), never Clear.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/keys/config");
    fs.add_symlink(b"/h/u/.ssh", b"/tmp/keys");
    fs.add_file(b"/h/u/.aws/credentials");
    fs.mkdir_all(b"/h/u/.gnupg");
    let prot = default_build(&fs);
    let res = resolve_subject_paths(
        &["/tmp/keys/config".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 1),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!all_clear(&res.outcomes), "{:?}", res.outcomes);
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::WalkCapReached(FsCap::Canonicalizations)
        )),
        "{:?}",
        res.outcomes
    );

    // Beside a Store hit: `~/.cargo -> /tmp/cargo`, reading
    // `/tmp/cargo/credentials` (alias `~/.cargo/credentials`, a store).
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/cargo/credentials");
    fs.add_symlink(b"/h/u/.cargo", b"/tmp/cargo");
    fs.add_file(b"/h/u/.aws/credentials");
    fs.mkdir_all(b"/h/u/.gnupg");
    let prot = default_build(&fs);
    let res = resolve_subject_paths(
        &["/tmp/cargo/credentials".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 1),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_store_hit(&res.outcomes), "{:?}", res.outcomes);
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::WalkCapReached(FsCap::Canonicalizations)
        )),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round9_alias_spelling_gets_an_independent_unlisted_equivalence() {
    // Review 7's correction to round 6, finding 3: an alias case decided by
    // a documented unlisted equivalence. `Cook\u{200B}ies` holds a zero-width
    // space (a default-ignorable code point, removed by the extended check),
    // so below `~/.config/google-chrome -> /tmp/profile` it may name
    // `Cookies`: Unread (§11 item 13), never Clear.
    let mut fs = FakeFs::new();
    fs.add_file("/tmp/profile/Cook\u{200B}ies".as_bytes());
    fs.mkdir_all(b"/h/u/.config");
    fs.add_symlink(b"/h/u/.config/google-chrome", b"/tmp/profile");
    let prot = default_build(&fs);
    let res = subject("/tmp/profile/Cook\u{200B}ies", AccessMode::Read, &prot, &fs);
    assert!(
        has_unread(&res.outcomes, |r| matches!(
            r,
            UnreadReason::UnlistedNameEquivalence { .. }
        )),
        "{:?}",
        res.outcomes
    );
}

#[test]
fn round9_f4_glob_spelling_and_matches_are_charged() {
    // Review 7, finding 4: relative `*` in `/h/u/proj` with one ordinary
    // match `a`. The relative spelling is built without an intermediate list
    // and every match's slot is charged, so under every allocation budget
    // the expansion either completes with its one match or reports the
    // allocation budget, and once it completes it completes for every larger
    // budget.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/proj/a");
    let mut completed_at = None;
    for n in 0..20_000usize {
        let mut budget = ComputeBudget::new(u64::MAX, n);
        let res = expand_shell_glob(
            &unquoted(b"*"),
            b"/h/u/proj",
            HOME,
            PartId::Operand {
                unit: UnitIndex(0),
                argv_index: 1,
            },
            AccessMode::Read,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut budget,
        );
        match res {
            Ok(exp) if budget.charge(0).is_ok() => {
                assert_eq!(exp.exact_matches.len(), 1, "{n}");
                assert_eq!(
                    exp.exact_matches[0].written.as_deref(),
                    Some(&b"/h/u/proj/a"[..])
                );
                completed_at.get_or_insert(n);
            }
            Ok(_) => assert!(completed_at.is_none(), "{n}"),
            Err(e) => {
                assert_eq!(e.reason, ExhaustReason::AllocationBudget, "{n}");
                assert!(completed_at.is_none(), "lost completion at {n}");
            }
        }
    }
    assert!(completed_at.is_some());
}

// ---------------------------------------------------------------------------
// 12. Rework Round 10 regressions (review round 8, D-155)
// ---------------------------------------------------------------------------

#[test]
fn round10_f1_ssh_member_folder_under_another_name_is_an_alias() {
    // Review 8, finding 1: `dev`'s `ssh_members` makes the ordinary folder
    // `~/.ssh/keys` an alias root. With the empty folder also named
    // `/mnt/keys` (a bind mount), `/mnt/keys/future` is
    // `~/.ssh/keys/future`: a hard deny.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.ssh/keys");
    fs.bind_dir(b"/h/u/.ssh/keys", b"/mnt/keys");
    let prot = default_build(&fs);
    let r = subject("/mnt/keys/future", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&r.outcomes, "credential-read"),
        "{:?}",
        r.outcomes
    );
}

#[test]
fn round10_sweep_store_root_is_read_on_devs_spelling() {
    // Sweep against `dev`'s root list: `dev`'s `ask_roots` reads
    // `~/.azure/accessTokens.json` (mixed case). On a case-sensitive volume
    // a link there to `/tmp/tok.json` makes `/tmp/tok.json` that store's
    // alias: a Store hit, not Clear.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/tok.json");
    fs.add_symlink(b"/h/u/.azure/accessTokens.json", b"/tmp/tok.json");
    let prot = default_build(&fs);
    let r = subject("/tmp/tok.json", AccessMode::Read, &prot, &fs);
    assert!(has_store_hit(&r.outcomes), "{:?}", r.outcomes);
}

#[test]
fn round10_f2_incomplete_reason_is_charged_before_it_is_copied() {
    // Review 8, finding 2: an untraversable `~/.azure` leaves the table
    // incomplete with an `UnresolvablePath` below it (at least 11 bytes). A scan
    // under an allocation budget smaller than that reason reports the
    // allocation budget (the copy is charged first); with room it returns
    // the reason. The order (charge, then clone) holds by construction.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/h/u/.azure");
    fs.set_dir_unreadable(b"/h/u/.azure", FsIoError::PermissionDenied);
    let prot = default_build(&fs);
    let mut aliases = RootAliases::default();
    let mut caps = FsCaps::with_default_limits();
    aliases
        .roots(
            &prot,
            &fs,
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert!(matches!(
        aliases.incomplete(),
        Some(UnreadReason::UnresolvablePath { .. })
    ));
    let mut tight = ComputeBudget::new(u64::MAX, 10);
    let err = match aliases.scan(b"/tmp/x", &prot, &fs, &mut caps, &mut tight) {
        Err(e) => e,
        Ok(_) => panic!("the reason's copy must be charged"),
    };
    assert_eq!(err.reason, ExhaustReason::AllocationBudget);
    let scan = aliases
        .scan(
            b"/tmp/x",
            &prot,
            &fs,
            &mut caps,
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert!(matches!(
        scan.unread,
        Some(UnreadReason::UnresolvablePath { .. })
    ));
}

#[test]
fn round10_f3_msal_prefix_test_matches_devs_lossy_lowercase() {
    // Review 8, finding 3: the MSAL prefix test is `dev`'s
    // `to_string_lossy().to_lowercase().starts_with(pre)`, now decided
    // without allocating. It agrees with `dev`'s expression on valid,
    // mixed-case and invalid UTF-8 names (64 `0xFF` bytes, which `dev`
    // expands to 192 bytes of U+FFFD).
    let prefix = "msal_token_cache.";
    let mut ff = b"msal_token_cache.".to_vec();
    ff.extend(std::iter::repeat_n(0xFF_u8, 64));
    let names: Vec<Vec<u8>> = vec![
        b"msal_token_cache.json".to_vec(),
        b"MSAL_TOKEN_CACHE.bin".to_vec(),
        b"msal_token_cache".to_vec(),
        b"msal_token_cachex".to_vec(),
        b"".to_vec(),
        ff.clone(),
        std::iter::repeat_n(0xFF_u8, 64).collect(),
        b"msal\xFF_token_cache.json".to_vec(),
        "MSAL_TO\u{212A}EN_CACHE.json".as_bytes().to_vec(),
        "\u{0130}msal_token_cache.json".as_bytes().to_vec(),
    ];
    for n in &names {
        let dev = String::from_utf8_lossy(n)
            .to_lowercase()
            .starts_with(prefix);
        assert_eq!(lossy_lowercase_starts_with(n, prefix), dev, "{n:?}");
    }
    assert!(lossy_lowercase_starts_with(&ff, prefix));

    // And the discovery itself: an MSAL entry with an invalid name is found
    // (a Store hit through a link to it), under a default budget.
    let mut fs = FakeFs::new();
    let mut entry = b"/h/u/.azure/".to_vec();
    entry.extend_from_slice(&ff);
    fs.add_file(&entry);
    fs.add_symlink(b"/h/u/proj/c", &entry);
    let prot = default_build(&fs);
    let root = literal(b"proj", AccessMode::Read, &fs);
    let res = check_recursive_root(
        &root,
        LinkPolicy {
            at_root: true,
            below_root: true,
        },
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_store_hit(&res.outcomes), "{:?}", res.outcomes);
}

// ---------------------------------------------------------------------------
// 13. Rework Round 11 regressions (review round 9, D-161)
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn round11_v1_f1_real_fs_1100_plain_operands_and_large_read_dir() {
    use std::os::unix::ffi::OsStrExt;

    // Review 9, V1 & finding 1: real-filesystem test on both Linux and macOS.
    // Resolves 1,100 plain existing files through both `resolve_subject_paths`
    // and `resolve_command_targets` with default caps and budget (no target
    // Unread or Exhausted), exercises `read_dir` on a 1,100-entry folder, and
    // confirms `canonicalize` runs all 4,096 default canonicalizations without
    // consuming `Stats` or `LinkReads`.
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();
    let dir = fake_home.join("d");
    std::fs::create_dir_all(fake_home.join(".ssh")).unwrap();
    std::fs::write(fake_home.join(".ssh/id_rsa"), b"fake-key").unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let dir_bytes = dir.as_os_str().as_bytes().to_vec();

    const COUNT: usize = 1_100;
    let mut names = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let name = format!("f{i:04}");
        std::fs::write(dir.join(&name), b"x").unwrap();
        names.push(name);
    }

    let resolver = FsResolver::new();
    // Separate builder caps/budget per round 4 finding 7 (tempdir parent size
    // is host-dependent).
    let prot = build_protected_set(
        &home_bytes,
        &dir_bytes,
        vec![],
        vec![],
        FoldRules::REV4,
        &resolver,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();

    // 1. `resolve_subject_paths` on 1,100 plain existing files with default caps.
    let mut subj_caps = FsCaps::with_default_limits();
    let mut subj_budget = ComputeBudget::with_default_limits();
    let subj = resolve_subject_paths(
        &names,
        None,
        false,
        AccessMode::Read,
        &prot,
        &resolver,
        &mut subj_caps,
        &mut subj_budget,
    )
    .expect("1,100 plain subject paths must fit default budget");
    assert_eq!(subj.targets.len(), COUNT);
    assert!(
        subj.targets
            .iter()
            .all(|t| matches!(t.resolution, TargetResolution::Resolved { .. })),
        "no target should be Unread"
    );
    assert_eq!(subj.outcomes.len(), COUNT);
    assert!(all_clear(&subj.outcomes), "{:?}", &subj.outcomes[..5]);
    assert!(!subj_budget.is_exhausted());

    // 2. `resolve_command_targets` (`cat f0000 ... f1099`) with default caps.
    let mut argv = Vec::with_capacity(COUNT + 1);
    argv.push(unquoted(b"cat"));
    for name in &names {
        argv.push(unquoted(name.as_bytes()));
    }
    let cmd_unit = unit(0, argv, vec![], Separator::Start, None);
    let cmd_eff = reader_effects("cat", COUNT + 1);
    let mut cmd_caps = FsCaps::with_default_limits();
    let mut cmd_budget = ComputeBudget::with_default_limits();
    let cmd = resolve_command_targets(
        &[cmd_unit],
        &[cmd_eff],
        &dir_bytes,
        &prot,
        &resolver,
        &mut cmd_caps,
        &mut cmd_budget,
    )
    .expect("1,100 plain command operands must fit default budget");
    assert_eq!(cmd.targets.len(), COUNT);
    assert!(
        cmd.targets
            .iter()
            .all(|t| matches!(t.resolution, TargetResolution::Resolved { .. })),
        "no command operand should be Unread"
    );
    assert_eq!(cmd.outcomes.len(), COUNT);
    assert!(all_clear(&cmd.outcomes), "{:?}", &cmd.outcomes[..5]);
    assert!(!cmd_budget.is_exhausted());

    // 3. `FsResolver::read_dir` on the 1,100-entry directory (V1: Linux RawDir
    //    and non-Linux Unix Dir charge identically and read every entry).
    let mut rd_caps = FsCaps::with_default_limits();
    let mut rd_budget = ComputeBudget::with_default_limits();
    let entries = resolver
        .read_dir(&dir_bytes, &mut rd_caps, &mut rd_budget)
        .expect("read_dir on 1,100 entries fits default limits");
    assert_eq!(entries.len(), COUNT);
    assert!(
        entries
            .iter()
            .all(|e| e.file_type == crate::policy::model::FileType::File)
    );
    assert_eq!(
        resolver.read_dir(
            &dir_bytes,
            &mut FsCaps::new(500, 10, 10, 10, 10),
            &mut ComputeBudget::with_default_limits(),
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::EntriesRead
        }))
    );
    assert_eq!(
        resolver.read_dir(
            &dir_bytes,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::new(1_000_000, 100),
        ),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );

    // 4. `FsResolver::canonicalize` reaches all 4,096 default canonicalizations
    //    on both Linux and macOS without touching `Stats` or `LinkReads` and
    //    without exhausting the 8 MiB allocation budget.
    let one_file = dir.join(&names[0]);
    let one_file_bytes = one_file.as_os_str().as_bytes();
    let mut canon_caps = FsCaps::with_default_limits();
    let mut canon_budget = ComputeBudget::with_default_limits();
    for i in 0..limits::FS_MAX_CANONICALIZATIONS {
        let got = resolver
            .canonicalize(one_file_bytes, &mut canon_caps, &mut canon_budget)
            .unwrap_or_else(|e| panic!("canonicalize #{i} failed: {e:?}"));
        assert_eq!(got, one_file_bytes);
    }
    assert_eq!(
        canon_caps.words_left(),
        FsCaps::new(
            limits::FS_MAX_ENTRIES_READ,
            limits::FS_MAX_DIR_OPENS,
            limits::FS_MAX_STATS,
            limits::FS_MAX_READLINKS,
            0,
        )
    );
    assert!(!canon_budget.is_exhausted());
    assert_eq!(
        resolver.canonicalize(one_file_bytes, &mut canon_caps, &mut canon_budget),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::Canonicalizations
        }))
    );
}

#[test]
fn round11_f1_4096_single_component_operands_clear_under_default_limits() {
    // Review 9, finding 1: 4,096 single-component-deep existing plain operands
    // under default caps and budget are Clear (matching `MAX_USES` = 4,096 and
    // `FS_MAX_CANONICALIZATIONS` = 4,096); operand 4,097 trips the cap.
    let mut fs = FakeFs::new();
    let mut names = Vec::with_capacity(limits::FS_MAX_CANONICALIZATIONS + 1);
    for i in 0..=limits::FS_MAX_CANONICALIZATIONS {
        let name = format!("f{i:04}");
        fs.add_file(format!("/{name}").as_bytes());
        names.push(name);
    }
    let prot = build_protected_set(
        HOME,
        b"/",
        vec![],
        vec![],
        FoldRules::REV4,
        &fs,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();

    let n = limits::FS_MAX_CANONICALIZATIONS;
    let subj = resolve_subject_paths(
        &names[..n],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("4,096 single-component subject paths fit default budget");
    assert_eq!(subj.targets.len(), n);
    assert_eq!(subj.outcomes.len(), n);
    assert!(all_clear(&subj.outcomes));

    let mut argv = Vec::with_capacity(n + 1);
    argv.push(unquoted(b"cat"));
    for name in &names[..n] {
        argv.push(unquoted(name.as_bytes()));
    }
    let cmd = resolve_command_targets(
        &[unit(0, argv, vec![], Separator::Start, None)],
        &[reader_effects("cat", n + 1)],
        b"/",
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("4,096 single-component command operands fit default budget");
    assert_eq!(cmd.targets.len(), n);
    assert_eq!(cmd.outcomes.len(), n);
    assert!(all_clear(&cmd.outcomes));

    // Operand 4,097 trips `Canonicalizations` (Unread, never Exhausted).
    let mut argv_over = Vec::with_capacity(n + 2);
    argv_over.push(unquoted(b"cat"));
    for name in &names {
        argv_over.push(unquoted(name.as_bytes()));
    }
    let over = resolve_command_targets(
        &[unit(0, argv_over, vec![], Separator::Start, None)],
        &[reader_effects("cat", n + 2)],
        b"/",
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_unread(&over.outcomes, |r| matches!(
        r,
        UnreadReason::WalkCapReached(FsCap::Canonicalizations)
    )));
    assert!(
        !over
            .outcomes
            .iter()
            .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_)))
    );
}

#[cfg(all(unix, not(target_os = "linux")))]
#[test]
fn round11_f1_fallback_canonicalize_checks_peak_before_allocating_and_charges_real_len() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    use crate::policy::v4::paths::resolver::{FALLBACK_CANON_OVERHEAD, FALLBACK_CANON_PEAK};

    // Non-Linux Unix companion to `round3_r2f5` (review 9, finding 1 & §8):
    // a short directory link expands to a 200+ byte canonical path. Any budget
    // below `FALLBACK_CANON_PEAK` fails with `AllocationBudget` BEFORE
    // `std::fs::canonicalize` runs; once `FALLBACK_CANON_PEAK` is available,
    // the call succeeds and deducts `output.len() + FALLBACK_CANON_OVERHEAD`
    // (not `2 * PATH_MAX`).
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let long_dir = root.join("l".repeat(200));
    std::fs::create_dir(&long_dir).unwrap();
    std::fs::write(long_dir.join("file"), b"x").unwrap();
    symlink(&long_dir, root.join("short")).unwrap();
    let input = root.join("short/file");
    let input = input.as_os_str().as_bytes();
    let output = long_dir.join("file");
    let output = output.as_os_str().as_bytes();
    assert!(input.len() < 256);
    assert!(output.len() > input.len() + 150);
    let resolver = FsResolver::new();

    for tight_alloc in [input.len() + 8, output.len(), FALLBACK_CANON_PEAK - 1] {
        let mut small = ComputeBudget::new(1_000_000, tight_alloc);
        assert_eq!(
            resolver.canonicalize(input, &mut FsCaps::with_default_limits(), &mut small),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            })),
            "budget {tight_alloc} must fail before std::fs::canonicalize runs"
        );
    }

    let mut exact_peak = ComputeBudget::new(1_000_000, FALLBACK_CANON_PEAK);
    assert_eq!(
        resolver.canonicalize(input, &mut FsCaps::with_default_limits(), &mut exact_peak),
        Ok(output.to_vec())
    );
    let charged = FALLBACK_CANON_PEAK - exact_peak.remaining_alloc_bytes();
    assert_eq!(charged, output.len() + FALLBACK_CANON_OVERHEAD);
}

#[test]
fn round11_charge_ordering_exact_minimum_alloc_budgets() {
    // Review 9, Test gaps ("Charge ordering"): as a proxy for allocation
    // counting in a library test, find the exact minimum allocation budget at
    // which each round 8 / round 10 charge site first succeeds (with 0 alloc
    // bytes left, failing at `min - 1` with `AllocationBudget`), and assert it
    // covers at least the full size of the copied data.
    fn find_min_alloc(mut attempt: impl FnMut(&mut ComputeBudget) -> bool) -> usize {
        let mut hi = 16usize;
        loop {
            let mut b = ComputeBudget::new(u64::MAX, hi);
            if attempt(&mut b) {
                break;
            }
            hi = hi.checked_mul(2).expect("must converge");
        }
        let mut lo = 0usize;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let mut b = ComputeBudget::new(u64::MAX, mid);
            if attempt(&mut b) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        assert!(lo > 0);
        let mut below = ComputeBudget::new(u64::MAX, lo - 1);
        assert!(!attempt(&mut below), "must fail at min - 1 ({})", lo - 1);
        assert_eq!(
            below.exhausted_reason(),
            Some(ExhaustReason::AllocationBudget)
        );
        let mut at = ComputeBudget::new(u64::MAX, lo);
        assert!(attempt(&mut at), "must succeed at min ({lo})");
        assert_eq!(at.remaining_alloc_bytes(), 0);
        lo
    }

    // 1. Incomplete-table reason copy (`RootAliases::scan`, review 8 finding 2).
    let mut long_data = b"/h/u/".to_vec();
    long_data.extend(std::iter::repeat_n(b'd', 180));
    let mut fs_inc = FakeFs::new();
    fs_inc.mkdir_all(&long_data);
    fs_inc.set_stat_error(&long_data, FsIoError::PermissionDenied);
    let prot_inc = build_with(&fs_inc, &[&long_data], &[]);
    let mut aliases_inc = RootAliases::default();
    aliases_inc
        .roots(
            &prot_inc,
            &fs_inc,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    let reason_len = match aliases_inc.incomplete() {
        Some(UnreadReason::UnresolvablePath { path }) => path.len(),
        other => panic!("expected UnresolvablePath, got {other:?}"),
    };
    assert_eq!(reason_len, long_data.len());

    let fs_clean = FakeFs::new();
    let prot_clean = build_with(&fs_clean, &[], &[]);
    let mut aliases_clean = RootAliases::default();
    aliases_clean
        .roots(
            &prot_clean,
            &fs_clean,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert!(aliases_clean.incomplete().is_none());

    // Single-component `/x` does not mutate `ancestor_stats`, so every probe
    // sees identical state.
    let min_inc = find_min_alloc(|b| {
        matches!(
            aliases_inc.scan(b"/x", &prot_inc, &fs_inc, &mut FsCaps::with_default_limits(), b),
            Ok(ref s) if s.unread.is_some()
        )
    });
    let min_clean = find_min_alloc(|b| {
        aliases_clean
            .scan(
                b"/x",
                &prot_clean,
                &fs_clean,
                &mut FsCaps::with_default_limits(),
                b,
            )
            .is_ok()
    });
    assert!(min_inc >= reason_len);
    assert_eq!(min_inc - min_clean, reason_len);

    // 2. MSAL entry copy (`RootAliases::spelled_roots`, review 8 finding 3).
    let mut msal_name = b"msal_token_cache.".to_vec();
    msal_name.extend(std::iter::repeat_n(0xFF_u8, 128));
    let mut other_name = b"other_entry_name_".to_vec();
    other_name.extend(std::iter::repeat_n(0xFF_u8, 128));
    assert_eq!(msal_name.len(), other_name.len());
    let msal_copy_len = b"/h/u/.azure".len() + 1 + msal_name.len();

    let mut fs_msal = FakeFs::new();
    let mut msal_path = b"/h/u/.azure/".to_vec();
    msal_path.extend_from_slice(&msal_name);
    fs_msal.add_symlink(&msal_path, b"/nowhere");
    let prot_msal = build_with(&fs_msal, &[], &[]);

    let mut fs_other = FakeFs::new();
    let mut other_path = b"/h/u/.azure/".to_vec();
    other_path.extend_from_slice(&other_name);
    fs_other.add_symlink(&other_path, b"/nowhere");
    let prot_other = build_with(&fs_other, &[], &[]);

    let min_msal = find_min_alloc(|b| {
        RootAliases::default()
            .roots(&prot_msal, &fs_msal, &mut FsCaps::with_default_limits(), b)
            .is_ok()
    });
    let min_other = find_min_alloc(|b| {
        RootAliases::default()
            .roots(
                &prot_other,
                &fs_other,
                &mut FsCaps::with_default_limits(),
                b,
            )
            .is_ok()
    });
    assert!(min_msal >= msal_copy_len);
    assert_eq!(min_msal - min_other, msal_copy_len);

    // 3a. `~/.ssh` member spelling in `RootAliases::push_ssh_members` (review 8 finding 1).
    let long_key = "k".repeat(121);
    let ssh_copy_len = b"/h/u/.ssh".len() + 1 + long_key.len();
    let mut fs_ssh_short = FakeFs::new();
    fs_ssh_short.add_symlink(b"/h/u/.ssh/k", b"/nowhere");
    let prot_ssh_short = build_with(&fs_ssh_short, &[], &[]);

    let mut fs_ssh_long = FakeFs::new();
    fs_ssh_long.add_symlink(format!("/h/u/.ssh/{long_key}").as_bytes(), b"/nowhere");
    let prot_ssh_long = build_with(&fs_ssh_long, &[], &[]);

    let min_ssh_short = find_min_alloc(|b| {
        RootAliases::default()
            .roots(
                &prot_ssh_short,
                &fs_ssh_short,
                &mut FsCaps::with_default_limits(),
                b,
            )
            .is_ok()
    });
    let min_ssh_long = find_min_alloc(|b| {
        RootAliases::default()
            .roots(
                &prot_ssh_long,
                &fs_ssh_long,
                &mut FsCaps::with_default_limits(),
                b,
            )
            .is_ok()
    });
    assert!(min_ssh_long >= ssh_copy_len);
    assert!(min_ssh_long - min_ssh_short >= 120);

    // 3b. `~/.ssh` member spelling in S8 `dir_has_existing_hard_deny_ssh_entry`
    //     (round 10 fix 2).
    let mut fs_s8_short = FakeFs::new();
    fs_s8_short.mkdir_all(b"/tmp/pub/sub");
    fs_s8_short.add_file(b"/tmp/pub/.ssh/k");
    fs_s8_short.add_symlink(b"/h/u/lnk", b"/tmp/pub/sub");
    let prot_s8_short = build_with(&fs_s8_short, &[], &[]);
    let root_s8_short = literal(b"lnk/../.ssh", AccessMode::Read, &fs_s8_short);

    let mut fs_s8_long = FakeFs::new();
    fs_s8_long.mkdir_all(b"/tmp/pub/sub");
    fs_s8_long.add_file(format!("/tmp/pub/.ssh/{long_key}").as_bytes());
    fs_s8_long.add_symlink(b"/h/u/lnk", b"/tmp/pub/sub");
    let prot_s8_long = build_with(&fs_s8_long, &[], &[]);
    let root_s8_long = literal(b"lnk/../.ssh", AccessMode::Read, &fs_s8_long);

    // Warm SharedSensitive so both runs measure the walk cleanly.
    let _ = SharedSensitive::for_protected(&prot_s8_long);
    let min_s8_long = find_min_alloc(|b| {
        matches!(
            check_recursive_root(
                &root_s8_long,
                LinkPolicy::default(),
                &[],
                &prot_s8_long,
                &fs_s8_long,
                &mut FsCaps::with_default_limits(),
                b,
            ),
            Ok(ref r) if !b.is_exhausted() && has_hard_deny(&r.outcomes, "credential-read")
        )
    });
    let _ = SharedSensitive::for_protected(&prot_s8_short);
    let min_s8_short = find_min_alloc(|b| {
        matches!(
            check_recursive_root(
                &root_s8_short,
                LinkPolicy::default(),
                &[],
                &prot_s8_short,
                &fs_s8_short,
                &mut FsCaps::with_default_limits(),
                b,
            ),
            Ok(ref r) if !b.is_exhausted() && has_hard_deny(&r.outcomes, "credential-read")
        )
    });
    assert!(min_s8_long >= ssh_copy_len);
    assert!(min_s8_long - min_s8_short >= 120);
}

/// P5 round 4 (review 3, findings 5 and 6; D-145 rule 4): a folder larger
/// than the listing cap on the way to a protected root is a gap scoped by
/// that root: `Through(root)` for an existing root, `AnyTarget` for
/// `~/.ssh` and for a root whose identity is unknown.
///
/// 1. A huge folder holding only Atrium's executable (the daemon's build
///    folder): `Through(exe)`, write-only; plain writes elsewhere stay Clear,
///    and the executable is still a hit by name.
#[test]
fn p5r4_huge_folder_holding_a_protected_file_is_a_gap_through_it() {
    let mut fs = FakeFs::new();
    for i in 0..(limits::FS_MAX_ENTRIES_READ + 16) {
        fs.add_file(format!("/h/u/build/deps/f{i:05}").as_bytes());
    }
    fs.add_file(b"/h/u/build/deps/atriumd");
    fs.add_file(b"/h/u/notes.txt");
    let prot = build_with(
        &fs,
        &[b"/h/u/.local/share/atrium"],
        &[b"/h/u/.config/atrium", b"/h/u/build/deps/atriumd"],
    );
    assert!(
        prot.identity_gaps.iter().any(|g| g.write_only
            && matches!(g.scope, GapScope::Through(_))
            && matches!(g.reason, UnreadReason::WalkCapReached(_))),
        "{:?}",
        prot.identity_gaps
    );
    assert!(
        !prot
            .identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget),
        "{:?}",
        prot.identity_gaps
    );
    for (path, access) in [
        ("notes.txt", AccessMode::Write),
        ("out.txt", AccessMode::Write),
    ] {
        let r = subject(path, access, &prot, &fs);
        assert!(all_clear(&r.outcomes), "{path}: {:?}", r.outcomes);
    }
    let exe = subject("build/deps/atriumd", AccessMode::Write, &prot, &fs);
    assert!(
        has_hard_deny(&exe.outcomes, "atrium-self"),
        "{:?}",
        exe.outcomes
    );
}

/// 2. Review 3's fixture: a case-sensitive home over the cap, no `.ssh`,
///    and `.SSH -> /vault`. The `~/.ssh` gap is `AnyTarget`, so a direct
///    read of `/vault/key` is Unread, never Clear.
#[test]
fn p5r4_huge_home_keeps_an_unlisted_ssh_alias_unread() {
    let mut fs = FakeFs::new();
    for i in 0..(limits::FS_MAX_ENTRIES_READ + 16) {
        fs.add_file(format!("/h/u/f{i:05}").as_bytes());
    }
    fs.add_file(b"/vault/key");
    fs.add_symlink(b"/h/u/.SSH", b"/vault");
    let prot = default_build(&fs);
    assert!(
        prot.identity_gaps
            .iter()
            .any(|g| g.scope == GapScope::AnyTarget
                && matches!(g.reason, UnreadReason::WalkCapReached(_))),
        "{:?}",
        prot.identity_gaps
    );
    let r = subject("/vault/key", AccessMode::Read, &prot, &fs);
    assert!(
        has_unread(&r.outcomes, |r| matches!(
            r,
            UnreadReason::WalkCapReached(_)
        )),
        "{:?}",
        r.outcomes
    );
}

/// 3. Review 3, finding 6: two hard-linked spellings don't prove a folder
///    folds case. `.npmrc`/`.Npmrc` name file A and `.NPMRC`/`leak` name
///    file B; listing finds `.NPMRC`, so reading `leak` is the identity hit,
///    not only the multiply-linked Ask.
#[test]
fn p5r4_hard_linked_spellings_are_listed_not_inferred() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.npmrc");
    fs.add_hard_link(b"/h/u/.npmrc", b"/h/u/.Npmrc");
    fs.add_file(b"/h/u/.NPMRC");
    fs.add_hard_link(b"/h/u/.NPMRC", b"/h/u/leak");
    let prot = default_build(&fs);
    let r = subject("leak", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&r.outcomes, "credential-read"),
        "{:?}",
        r.outcomes
    );
}

#[test]
fn round11_r10f1_ssh_member_file_linked_tree_and_cutoff_cases() {
    // Review 9, Test gaps for round 10 finding 1:
    // 1. A member file reached through a hard link or bound member folder.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_work");
    fs.add_hard_link(b"/h/u/.ssh/id_work", b"/tmp/hl_key");
    fs.add_file(b"/h/u/.ssh/id_work.pub");
    fs.add_hard_link(b"/h/u/.ssh/id_work.pub", b"/tmp/hl_pub");
    fs.add_file(b"/h/u/.ssh/keys/id_team");
    fs.add_file(b"/h/u/.ssh/keys/id_team.pub");
    fs.bind_dir(b"/h/u/.ssh/keys", b"/mnt/keys");
    let prot = default_build(&fs);

    let hl_priv = subject("/tmp/hl_key", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&hl_priv.outcomes, "credential-read"),
        "{:?}",
        hl_priv.outcomes
    );
    assert!(hl_priv.multiply_linked_file);

    let hl_pub = subject("/tmp/hl_pub", AccessMode::Read, &prot, &fs);
    assert!(all_clear(&hl_pub.outcomes), "{:?}", hl_pub.outcomes);
    assert!(hl_pub.multiply_linked_file);

    let bound_priv = subject("/mnt/keys/id_team", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&bound_priv.outcomes, "credential-read"),
        "{:?}",
        bound_priv.outcomes
    );
    let bound_pub = subject("/mnt/keys/id_team.pub", AccessMode::Read, &prot, &fs);
    assert!(all_clear(&bound_pub.outcomes), "{:?}", bound_pub.outcomes);

    // 2a. A subfolder reached through a folder linked into `~/.ssh`: linked
    //     trees are NOT alias roots (matching `dev`'s `ssh_members`), though
    //     files inside them are members and `links_below` reaches the linked tree.
    let mut fs = FakeFs::new();
    fs.add_file(b"/tmp/ext/sub/secret");
    fs.mkdir_all(b"/h/u/.ssh");
    fs.add_symlink(b"/h/u/.ssh/ext", b"/tmp/ext");
    fs.bind_dir(b"/tmp/ext/sub", b"/mnt/sub");
    fs.add_symlink(b"/h/u/proj/link_ext", b"/tmp/ext");
    let prot = default_build(&fs);

    let absent_under_linked = subject("/mnt/sub/future", AccessMode::Read, &prot, &fs);
    assert!(
        all_clear(&absent_under_linked.outcomes),
        "linked tree subfolder must not become an alias root: {:?}",
        absent_under_linked.outcomes
    );
    let existing_member = subject("/mnt/sub/secret", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&existing_member.outcomes, "credential-read"),
        "{:?}",
        existing_member.outcomes
    );
    // The linked folder itself is protected (§11 item 17, D-145 item 3,
    // D-176 item 3; changed in P5 round 3 for review 2, finding 9): reading
    // it is a hit, as `ls vault/work` is.
    let list_linked = subject("/tmp/ext", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&list_linked.outcomes, "credential-read"),
        "{:?}",
        list_linked.outcomes
    );
    let below_linked = subject("/tmp/ext/future", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&below_linked.outcomes, "credential-read"),
        "{:?}",
        below_linked.outcomes
    );
    let proj_root = literal(b"proj", AccessMode::Read, &fs);
    let followed = check_recursive_root(
        &proj_root,
        LinkPolicy {
            at_root: true,
            below_root: true,
        },
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&followed.outcomes, "credential-read"),
        "{:?}",
        followed.outcomes
    );

    // 2b. When `~/.ssh` itself is a symlink, its direct subfolders are still
    //     member folders (alias roots), matching `dev`'s `ssh_members`.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/real_ssh/keys");
    fs.add_symlink(b"/h/u/.ssh", b"/tmp/real_ssh");
    fs.bind_dir(b"/tmp/real_ssh/keys", b"/mnt/keys");
    let prot = default_build(&fs);
    let via_linked_ssh = subject("/mnt/keys/future", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny(&via_linked_ssh.outcomes, "credential-read"),
        "{:?}",
        via_linked_ssh.outcomes
    );

    // 3. `/mnt/keys` when `~/.ssh` has more than 1,024 entries: `dev`'s
    //    `ssh_members` stops silently at 1,024 entries (D-145), so an empty
    //    member folder past the cutoff is Clear (no HardDeny and no Unread).
    let mut fs = FakeFs::new();
    for i in 0..1_024 {
        fs.add_file(format!("/h/u/.ssh/a{i:04}").as_bytes());
    }
    fs.mkdir_all(b"/h/u/.ssh/zz_keys");
    fs.bind_dir(b"/h/u/.ssh/zz_keys", b"/mnt/keys");
    let prot = default_build(&fs);
    assert!(prot.identity_gaps.is_empty(), "{:?}", prot.identity_gaps);
    let past_cutoff = subject("/mnt/keys/future", AccessMode::Read, &prot, &fs);
    assert!(
        all_clear(&past_cutoff.outcomes),
        "silent 1,024-entry cutoff must stay Clear as on dev: {:?}",
        past_cutoff.outcomes
    );
}

#[test]
fn round11_r10fix2_ssh_below_root_and_alias_spelling() {
    // Review 9, Test gaps for round 10 fix 2:
    // 1. Home root `~` with `~/.ssh/id_rsa` is S8-exempt (§5, §10 row 16):
    //    StoreHit, never HardDenyHit.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    let prot = default_build(&fs);
    let home_root = literal(b"~", AccessMode::Read, &fs);
    let home_res = check_recursive_root(
        &home_root,
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&home_res.outcomes),
        "{:?}",
        home_res.outcomes
    );
    assert!(has_store_hit(&home_res.outcomes), "{:?}", home_res.outcomes);

    // 2. Root `~/proj` reaching `~/.ssh` below it through a followed link
    //    (`rg -L x ~/proj`): HardDenyHit without filter, Unread under filter.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/proj/sub/to_ssh", b"/h/u/.ssh");
    let prot = default_build(&fs);
    let proj_root = literal(b"~/proj", AccessMode::Read, &fs);
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    let unfiltered = check_recursive_root(
        &proj_root,
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&unfiltered.outcomes, "credential-read"),
        "{:?}",
        unfiltered.outcomes
    );
    let filter_rs = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let filtered = check_recursive_root(
        &proj_root,
        follow,
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&filtered.outcomes),
        "{:?}",
        filtered.outcomes
    );
    assert!(has_unread(&filtered.outcomes, |r| matches!(
        r,
        UnreadReason::FollowedLinkUnderFilter { .. }
    )));

    // 3. Alias spelling of the same cases: `~/.ssh` bound at `/mnt/keys`
    //    (real path `/mnt/keys`, alias spelling `~/.ssh`).
    //    (a) Recursive root `/mnt/keys` with filter `*.rs` and `id_rsa` present:
    //        S8 names entries on the alias spelling `~/.ssh` -> HardDenyHit.
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.bind_dir(b"/h/u/.ssh", b"/mnt/keys");
    fs.add_symlink(b"/h/u/proj/sub/to_alias", b"/mnt/keys");
    let prot = default_build(&fs);
    let alias_root = literal(b"/mnt/keys", AccessMode::Read, &fs);
    let alias_s8 = check_recursive_root(
        &alias_root,
        LinkPolicy::default(),
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&alias_s8.outcomes, "credential-read"),
        "{:?}",
        alias_s8.outcomes
    );
    //    (b) `rg -L x ~/proj` reaching the alias `/mnt/keys`: HardDenyHit.
    let proj_alias = check_recursive_root(
        &literal(b"~/proj", AccessMode::Read, &fs),
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&proj_alias.outcomes, "credential-read"),
        "{:?}",
        proj_alias.outcomes
    );
    //    (c) Negative check on the alias spelling: `/mnt/keys` holding only
    //        `id_rsa.pub` and `config` stays StoreHit (never HardDenyHit).
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa.pub");
    fs.add_file(b"/h/u/.ssh/config");
    fs.bind_dir(b"/h/u/.ssh", b"/mnt/keys");
    let prot = default_build(&fs);
    let alias_pub = check_recursive_root(
        &literal(b"/mnt/keys", AccessMode::Read, &fs),
        LinkPolicy::default(),
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&alias_pub.outcomes),
        "{:?}",
        alias_pub.outcomes
    );
    assert!(
        has_store_hit(&alias_pub.outcomes),
        "{:?}",
        alias_pub.outcomes
    );

    //    (d) Written subfolder spelling `lnk/../.ssh/sub` (real `/tmp/pub/.ssh/sub`):
    //        HardDenyHit by written spelling even when only `.pub` exists.
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/tmp/pub/sub");
    fs.add_file(b"/tmp/pub/.ssh/sub/id_key.pub");
    fs.add_symlink(b"/h/u/lnk", b"/tmp/pub/sub");
    let prot = default_build(&fs);
    let sub_pub = check_recursive_root(
        &literal(b"lnk/../.ssh/sub", AccessMode::Read, &fs),
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    // Under dev's Sensitive::hit (deny.rs:523-532) over Analysis::all_paths
    // (contract §5, D-147, D-149, D-154), the lexically normalised written
    // spelling under the ssh folder is a HardDenyHit("credential-read") for
    // any non-empty non-public entry, even when nothing exists there.
    let expected_written = [HOME, b".ssh".as_slice(), b"sub".as_slice()].join(&b'/');
    assert!(
        has_hard_deny(&sub_pub.outcomes, "credential-read"),
        "{:?}",
        sub_pub.outcomes
    );
    assert!(
        sub_pub.outcomes.iter().any(|r| matches!(
            &r.outcome,
            PartOutcome::HardDenyHit(h)
                if h.hard_deny_id == Some("credential-read")
                    && matches!(
                        &h.matched,
                        crate::policy::model::HitMatch::ProtectedPath { path }
                            if path.as_slice() == expected_written.as_slice()
                    )
        )),
        "{:?}",
        sub_pub.outcomes
    );

    // Round 10 fix 2 S8 subfolder walk under a written ssh root spelling:
    // unlike its subfolder, the ssh dir itself is not a Sensitive::hit on
    // Read (deny.rs:523-524), so S8 walks the real folder naming entries on
    // the written spelling: only a public key in the subfolder keeps StoreHit
    // (no HardDenyHit), while adding a private key triggers S8 HardDenyHit
    // even under a *.rs filter.
    let written_ssh_root = [b"lnk".as_slice(), b"..", b".ssh"].join(&b'/');
    let ssh_pub = check_recursive_root(
        &literal(&written_ssh_root, AccessMode::Read, &fs),
        LinkPolicy::default(),
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        !has_any_hard_deny(&ssh_pub.outcomes),
        "{:?}",
        ssh_pub.outcomes
    );
    assert!(has_store_hit(&ssh_pub.outcomes), "{:?}", ssh_pub.outcomes);

    fs.add_file(b"/tmp/pub/.ssh/sub/id_key");
    let prot = default_build(&fs);
    let ssh_priv = check_recursive_root(
        &literal(&written_ssh_root, AccessMode::Read, &fs),
        LinkPolicy::default(),
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&ssh_priv.outcomes, "credential-read"),
        "{:?}",
        ssh_priv.outcomes
    );
    let sub_priv = check_recursive_root(
        &literal(b"lnk/../.ssh/sub", AccessMode::Read, &fs),
        LinkPolicy::default(),
        std::slice::from_ref(&filter_rs),
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&sub_priv.outcomes, "credential-read"),
        "{:?}",
        sub_priv.outcomes
    );
}

#[cfg(target_os = "macos")]
#[test]
fn round11_macos_real_fs_firmlink_strip_and_mixed_case_ssh() {
    use std::os::unix::ffi::OsStrExt;

    // Review 9, Test gaps (macOS): exercise `/System/Volumes/Data/<tmp>`
    // firmlink stripping and mixed-case `~/.SSH` canonicalization against a
    // real macOS volume (always in a tempdir with a fake HOME, never real ~).
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();

    std::fs::create_dir_all(fake_home.join(".ssh")).unwrap();
    std::fs::create_dir_all(fake_home.join("proj")).unwrap();
    std::fs::write(fake_home.join(".ssh/id_rsa"), b"fake-key").unwrap();
    std::fs::write(fake_home.join(".ssh/id_rsa.pub"), b"fake-pub").unwrap();
    std::fs::write(fake_home.join(".ssh/config"), b"Host example\n").unwrap();
    std::fs::write(fake_home.join("proj/ordinary.txt"), b"hello").unwrap();

    let resolver = FsResolver::new();
    let prot = build_protected_set(
        &home_bytes,
        &home_bytes,
        vec![],
        vec![],
        FoldRules::REV4,
        &resolver,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();

    // 1. `/System/Volumes/Data/<fake_home>`: real canonicalization + firmlink strip.
    let stripped_home = std::str::from_utf8(crate::policy::v4::paths::sensitive::strip_firmlink(
        &home_bytes,
    ))
    .expect("tempdir path is UTF-8");
    let data_home = format!("/System/Volumes/Data{stripped_home}");
    let data_key = format!("{data_home}/.ssh/id_rsa");
    let data_absent_aws = format!("{data_home}/.aws/credentials");
    let data_ordinary = format!("{data_home}/proj/ordinary.txt");

    let canon_data_key = resolver
        .canonicalize(
            data_key.as_bytes(),
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("canonicalizing /System/Volumes/Data/<tmp> succeeds on macOS");
    assert_eq!(
        crate::policy::v4::paths::sensitive::strip_firmlink(&canon_data_key),
        crate::policy::v4::paths::sensitive::strip_firmlink(
            fake_home.join(".ssh/id_rsa").as_os_str().as_bytes()
        )
    );

    let hit_existing = resolve_subject_paths(
        &[data_key],
        None,
        false,
        AccessMode::Read,
        &prot,
        &resolver,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&hit_existing.outcomes, "credential-read"),
        "{:?}",
        hit_existing.outcomes
    );

    // Absent `~/.aws/credentials` spelled via `/System/Volumes/Data`: `.aws`
    // does not exist, so ONLY firmlink stripping + listed fold catches it.
    let mut absent_target = resolve_literal(
        data_absent_aws.as_bytes(),
        &home_bytes,
        &home_bytes,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &resolver,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(matches!(
        absent_target.resolution,
        TargetResolution::Resolved { .. }
    ));
    // Verify canonical path alone (without written spelling) also strips the firmlink.
    absent_target.written = None;
    assert!(matches!(
        check_target(&absent_target, &prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
    ));

    let clear_ordinary = resolve_subject_paths(
        &[data_ordinary],
        None,
        false,
        AccessMode::Read,
        &prot,
        &resolver,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        all_clear(&clear_ordinary.outcomes),
        "{:?}",
        clear_ordinary.outcomes
    );

    // 2. Mixed-case `~/.SSH` on the real volume.
    let expected_canon_key = fake_home.join(".ssh/id_rsa");
    if fake_home.join(".SSH/ID_RSA").exists() {
        // Case-insensitive APFS volume: canonicalize restores on-disk casing.
        let mixed_path = fake_home.join(".SSH/ID_RSA");
        let canon = resolver
            .canonicalize(
                mixed_path.as_os_str().as_bytes(),
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .expect("mixed-case canonicalize succeeds on case-insensitive APFS");
        assert_eq!(canon, expected_canon_key.as_os_str().as_bytes());

        let lit = resolve_literal(
            b"~/.SSH/ID_RSA",
            &home_bytes,
            &home_bytes,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &resolver,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(matches!(
            lit.resolution,
            TargetResolution::Resolved { ref canonical, .. }
                if canonical.as_slice() == expected_canon_key.as_os_str().as_bytes()
        ));
    }

    for p in ["~/.SSH/ID_RSA", "~/.SSH/absent_key"] {
        let res = resolve_subject_paths(
            &[p.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &resolver,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(
            has_hard_deny(&res.outcomes, "credential-read"),
            "{p}: {:?}",
            res.outcomes
        );
    }
    for p in ["~/.SSH/ID_RSA.PUB", "~/.SSH/CONFIG"] {
        let res = resolve_subject_paths(
            &[p.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot,
            &resolver,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(all_clear(&res.outcomes), "{p}: {:?}", res.outcomes);
    }
    let write_cfg = resolve_subject_paths(
        &["~/.SSH/CONFIG".to_string()],
        None,
        false,
        AccessMode::Write,
        &prot,
        &resolver,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny(&write_cfg.outcomes, "credential-read"),
        "{:?}",
        write_cfg.outcomes
    );
}

// ---------------------------------------------------------------------------
// 14. Rework Round 12 regressions
// ---------------------------------------------------------------------------

#[test]
fn round12_hard_deny_target_suppresses_incomplete_alias_table_unread() {
    // Round 12 (failure 1): when `check_target_into` already established a
    // definitive HardDenyHit on a resolved target, `push_target_records` must
    // not attach a spurious Unread from an incomplete `RootAliases` table
    // (contract §1, §5; ProtectedSet::identity_gaps; D-144, D-145; review 7
    // finding 3). Other targets in the same call and Store hits still keep
    // their Unread reasons.
    let join_home = |parts: &[&[u8]]| -> Vec<u8> {
        let mut out = HOME.to_vec();
        for p in parts {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        out
    };
    let ssh_dir = join_home(&[b".ssh"]);
    let aws_cred = join_home(&[b".aws", b"credentials"]);
    let gnupg_dir = join_home(&[b".gnupg"]);
    let gnupg_key = join_home(&[b".gnupg", b"k"]);
    let pypirc = join_home(&[b".pypirc"]);
    let proj_readme = join_home(&[b"proj", b"readme"]);
    let proj_link = join_home(&[b"proj", b"link_aws"]);
    let azure_dir = join_home(&[b".azure"]);

    // 1. Unlistable ssh folder (marks `RootAliases::incomplete` via
    //    `push_ssh_members`, commit 8471af06).
    let mut fs = FakeFs::new();
    fs.mkdir_all(&ssh_dir);
    fs.set_dir_read_error(&ssh_dir, FsIoError::PermissionDenied);
    fs.add_file(&aws_cred);
    fs.add_file(&gnupg_key);
    fs.add_file(&pypirc);
    fs.add_file(&proj_readme);
    fs.add_symlink(&proj_link, &aws_cred);
    let prot = default_build(&fs);

    let aws_arg = String::from_utf8(aws_cred.clone()).unwrap();
    let single = subject(&aws_arg, AccessMode::Read, &prot, &fs);
    assert!(has_hard_deny(&single.outcomes, "credential-read"));
    assert!(
        !has_unread(&single.outcomes, |_| true),
        "{:?}",
        single.outcomes
    );

    // Multi-target call: target 0 (HardDenyHit) gets no Unread, while target 1
    // (ordinary file) still gets its AnyTarget Unread.
    let multi = resolve_subject_paths(
        &[aws_arg.clone(), "proj/readme".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(multi.outcomes.iter().any(|r| {
        r.part == PartId::SubjectPath { path_index: 0 }
            && matches!(
                r.outcome,
                PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
            )
    }));
    assert!(
        !multi.outcomes.iter().any(|r| {
            r.part == PartId::SubjectPath { path_index: 0 }
                && matches!(r.outcome, PartOutcome::Unread(_))
        }),
        "{:?}",
        multi.outcomes
    );
    assert!(
        multi.outcomes.iter().any(|r| {
            r.part == PartId::SubjectPath { path_index: 1 }
                && matches!(
                    r.outcome,
                    PartOutcome::Unread(UnreadReason::UnresolvablePath { .. })
                )
        }),
        "{:?}",
        multi.outcomes
    );

    // Command flow (`cat <aws_cred>`): HardDenyHit and no Unread.
    let cmd = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(&aws_cred)],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&cmd.outcomes, "credential-read"));
    assert!(!has_unread(&cmd.outcomes, |_| true), "{:?}", cmd.outcomes);

    // Recursive root that is itself a HardDenyHit: no spurious Unread.
    let rec = check_recursive_root(
        &literal(&gnupg_dir, AccessMode::Read, &fs),
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&rec.outcomes, "credential-read"));
    assert!(!has_unread(&rec.outcomes, |_| true), "{:?}", rec.outcomes);

    // Filter-selected symlink to a HardDenyHit: Filter part gets HardDenyHit
    // and no spurious Unread.
    let filt = resolve_subject_paths(
        &["proj".to_string()],
        Some("link_aws"),
        true,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(filt.outcomes.iter().any(|r| {
        r.part == PartId::Filter { unit: None }
            && matches!(
                r.outcome,
                PartOutcome::HardDenyHit(ref h) if h.hard_deny_id == Some("credential-read")
            )
    }));
    assert!(
        !filt.outcomes.iter().any(|r| {
            r.part == PartId::Filter { unit: None } && matches!(r.outcome, PartOutcome::Unread(_))
        }),
        "{:?}",
        filt.outcomes
    );

    // Store hit still keeps both its StoreHit and its Unread.
    let store_arg = String::from_utf8(pypirc).unwrap();
    let store = subject(&store_arg, AccessMode::Read, &prot, &fs);
    assert!(has_store_hit(&store.outcomes) && has_unread(&store.outcomes, |_| true));

    // 2. Unlistable azure folder (marks `RootAliases::incomplete` in
    //    `spelled_roots`): HardDenyHit target gets no spurious Unread.
    let mut azure_fs = FakeFs::new();
    azure_fs.mkdir_all(&azure_dir);
    azure_fs.set_dir_read_error(&azure_dir, FsIoError::PermissionDenied);
    azure_fs.add_file(&aws_cred);
    let azure_prot = default_build(&azure_fs);
    let azure_key = subject(&aws_arg, AccessMode::Read, &azure_prot, &azure_fs);
    assert!(has_hard_deny(&azure_key.outcomes, "credential-read"));
    assert!(
        !has_unread(&azure_key.outcomes, |_| true),
        "{:?}",
        azure_key.outcomes
    );

    // 3. Canonicalizations cap = 1 (enough to resolve target, cuts off
    //    `RootAliases::roots`): HardDenyHit target gets no spurious Unread.
    let mut cap_fs = FakeFs::new();
    cap_fs.mkdir_all(&ssh_dir);
    cap_fs.mkdir_all(&gnupg_dir);
    cap_fs.add_file(&aws_cred);
    let cap_prot = default_build(&cap_fs);
    let cap_res = resolve_subject_paths(
        &[aws_arg],
        None,
        false,
        AccessMode::Read,
        &cap_prot,
        &cap_fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 1),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&cap_res.outcomes, "credential-read"));
    assert!(
        !has_unread(&cap_res.outcomes, |_| true),
        "{:?}",
        cap_res.outcomes
    );
}

// ---------------------------------------------------------------------------
// 15. Rework Round 13 regressions (review round 10)
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn expected_dir_peak_headroom(dir: &std::path::Path) -> usize {
    #[cfg(target_os = "linux")]
    {
        let _ = dir;
        0
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::MetadataExt;

        use crate::policy::v4::paths::resolver::{
            DIR_STREAM_ALLOC, NAME_ALLOC_PEAK, dir_stream_peak_for_blksize,
        };

        let blk = usize::try_from(std::fs::metadata(dir).expect("stat dir").blksize())
            .expect("non-negative blksize");
        dir_stream_peak_for_blksize(blk)
            .saturating_sub(DIR_STREAM_ALLOC)
            .saturating_add(NAME_ALLOC_PEAK)
    }
}

#[cfg(unix)]
#[test]
fn round13_read_dir_charges_dir_stream_alloc_and_single_dir_open() {
    use std::os::unix::ffi::OsStrExt;

    use crate::policy::model::{DirEntry, FileType};
    use crate::policy::v4::paths::resolver::DIR_STREAM_ALLOC;

    // Review 10, finding 1; review 11, finding 1; review 12, finding 1 (§2, §8):
    // `FsResolver::read_dir` always deducts `DIR_STREAM_ALLOC` (256 bytes,
    // equal to `DIR_STREAM_OVERHEAD`) permanently per listing on both Linux and
    // non-Linux Unix (regardless of `st_blksize`), while on non-Linux Unix it
    // checks the full transient peak headroom (`stream_peak - DIR_STREAM_ALLOC
    // + NAME_ALLOC_PEAK`, covering the freed `dd_buf` and per-entry `CString`)
    // without permanently deducting it. A single `DirOpens` cap unit is charged
    // per listing.
    assert_eq!(DIR_STREAM_ALLOC, 256);

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let tiny = root.join("tiny");
    let empty = root.join("empty");
    std::fs::create_dir(&tiny).unwrap();
    std::fs::create_dir(&empty).unwrap();
    std::fs::write(tiny.join("a"), b"1").unwrap();
    std::fs::write(tiny.join("bb"), b"22").unwrap();

    let tiny_bytes = tiny.as_os_str().as_bytes();
    let empty_bytes = empty.as_os_str().as_bytes();
    let resolver = FsResolver::new();
    let peak_tiny = expected_dir_peak_headroom(&tiny);
    let peak_empty = expected_dir_peak_headroom(&empty);

    // `push_entry_charged` allocates the initial 8-slot `Vec<DirEntry>` buffer
    // once for 1..=8 entries plus each entry's name bytes; `charge_path_conversion`
    // adds `path.len() + 1` only when `path.len() >= 256`.
    let path_conv_tiny = if tiny_bytes.len() >= 256 {
        tiny_bytes.len() + 1
    } else {
        0
    };
    let entries_bytes = path_conv_tiny + 8 * std::mem::size_of::<DirEntry>() + 1 + 2;
    let tiny_deducted = entries_bytes + 256;
    let tiny_exact_need = tiny_deducted + peak_tiny;

    // 1. Allocation budgets below `tiny_deducted + peak_tiny` must exhaust
    //    `AllocationBudget`; `tiny_exact_need` succeeds with `peak_tiny` bytes
    //    remaining (total deducted == `entries_bytes + 256`).
    for tight in [entries_bytes, tiny_deducted - 1, tiny_exact_need - 1] {
        let mut budget = ComputeBudget::new(1_000_000, tight);
        assert_eq!(
            resolver.read_dir(tiny_bytes, &mut FsCaps::with_default_limits(), &mut budget),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            })),
            "budget {tight} must exhaust AllocationBudget"
        );
    }

    let mut exact = ComputeBudget::new(1_000_000, tiny_exact_need);
    let mut entries = resolver
        .read_dir(tiny_bytes, &mut FsCaps::with_default_limits(), &mut exact)
        .expect("exact tiny_exact_need budget must succeed");
    assert_eq!(exact.remaining_alloc_bytes(), peak_tiny);
    assert_eq!(
        tiny_exact_need - exact.remaining_alloc_bytes(),
        tiny_deducted
    );
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        entries,
        vec![
            DirEntry {
                name: b"a".to_vec(),
                file_type: FileType::File,
            },
            DirEntry {
                name: b"bb".to_vec(),
                file_type: FileType::File,
            },
        ]
    );

    // 2. Cross-platform total-charge parity check: total deducted bytes match
    //    `entries_bytes + 256` identically on Linux and non-Linux Unix, and an
    //    empty directory deducts `path_conv_empty + 256`.
    let start_alloc = 1_000_000usize;
    let mut parity_budget = ComputeBudget::new(1_000_000, start_alloc);
    let parity_entries = resolver
        .read_dir(
            tiny_bytes,
            &mut FsCaps::with_default_limits(),
            &mut parity_budget,
        )
        .unwrap();
    assert_eq!(parity_entries.len(), 2);
    assert_eq!(
        start_alloc - parity_budget.remaining_alloc_bytes(),
        tiny_deducted
    );

    let path_conv_empty = if empty_bytes.len() >= 256 {
        empty_bytes.len() + 1
    } else {
        0
    };
    let empty_deducted = path_conv_empty + 256;
    let empty_exact_need = empty_deducted + peak_empty;
    let mut empty_below = ComputeBudget::new(1_000_000, empty_exact_need - 1);
    assert_eq!(
        resolver.read_dir(
            empty_bytes,
            &mut FsCaps::with_default_limits(),
            &mut empty_below,
        ),
        Err(ResolveError::Exhausted(Exhausted {
            reason: ExhaustReason::AllocationBudget
        }))
    );
    let mut empty_exact = ComputeBudget::new(1_000_000, empty_exact_need);
    assert_eq!(
        resolver.read_dir(
            empty_bytes,
            &mut FsCaps::with_default_limits(),
            &mut empty_exact,
        ),
        Ok(Vec::new())
    );
    assert_eq!(empty_exact.remaining_alloc_bytes(), peak_empty);
    assert_eq!(
        empty_exact_need - empty_exact.remaining_alloc_bytes(),
        empty_deducted
    );

    // 3. `DirOpens` cap at 1: one listing succeeds (no second open from
    //    `Dir::read_from`, zero `LinkReads` or `Canonicalizations` consumed),
    //    and a second listing fails with `CapReached(DirOpens)`.
    let mut one_open = FsCaps::new(100, 1, 100, 0, 0);
    let first = resolver
        .read_dir(
            tiny_bytes,
            &mut one_open,
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("single DirOpens cap must allow one read_dir");
    assert_eq!(first.len(), 2);
    assert_eq!(
        resolver.read_dir(
            tiny_bytes,
            &mut one_open,
            &mut ComputeBudget::with_default_limits(),
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::DirOpens
        }))
    );

    // Precharging `DirOpens` precedes `DIR_STREAM_ALLOC`: zero `DirOpens`
    // returns `CapReached(DirOpens)` without exhausting a 0-alloc budget.
    let mut zero_alloc = ComputeBudget::new(1_000_000, 0);
    assert_eq!(
        resolver.read_dir(
            tiny_bytes,
            &mut FsCaps::new(100, 0, 100, 0, 0),
            &mut zero_alloc,
        ),
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::DirOpens
        }))
    );
    assert!(!zero_alloc.is_exhausted());
}

#[test]
fn round13_alias_only_hard_deny_suppresses_incomplete_table_unread() {
    // Review 10, test gap for round 12 fix 1 (contract §1 step 2, §5; D-144,
    // D-145, D-154): when a HardDenyHit comes ONLY from the alias spelling of
    // a bind-mounted home `.ssh` written outside home and the alias table is
    // incomplete, no spurious Unread from the incomplete table is emitted,
    // both directly and through `check_recursive_root`'s followed-link walk.
    let join_home = |parts: &[&[u8]]| -> Vec<u8> {
        let mut out = HOME.to_vec();
        for p in parts {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        out
    };
    let ssh_dir = join_home(&[b".ssh"]);
    let ssh_sub = join_home(&[b".ssh", b"sub"]);
    let ssh_pub = join_home(&[b".ssh", b"id_rsa.pub"]);
    let ssh_cfg = join_home(&[b".ssh", b"config"]);
    let ssh_absent_expected = join_home(&[b".ssh", b"absent_key"]);
    let azure_dir = join_home(&[b".azure"]);
    let aws_cred = join_home(&[b".aws", b"credentials"]);
    let gnupg_dir = join_home(&[b".gnupg"]);

    let has_hard_deny_path = |outcomes: &[PartResult], expected: &[u8]| -> bool {
        outcomes.iter().any(|r| {
            matches!(
                &r.outcome,
                PartOutcome::HardDenyHit(h)
                    if h.hard_deny_id == Some("credential-read")
                        && matches!(
                            &h.matched,
                            HitMatch::ProtectedPath { path } if path.as_slice() == expected
                        )
            )
        })
    };
    let unread_count = |outcomes: &[PartResult]| -> usize {
        outcomes
            .iter()
            .filter(|r| matches!(r.outcome, PartOutcome::Unread(_)))
            .count()
    };

    // 1. Direct checks with an incomplete alias table AND an `AnyTarget` gap
    //    in `ProtectedSet` (unlistable `.azure` folder present before
    //    `build_protected_set`: `folded_spellings` for `.azure/accesstokens.json`
    //    records an `AnyTarget` gap, and `RootAliases::spelled_roots` marks the
    //    alias table incomplete with the same reason).
    let mut fs = FakeFs::new();
    fs.mkdir_all(&ssh_sub);
    fs.add_file(&ssh_pub);
    fs.add_file(&ssh_cfg);
    fs.bind_dir(&ssh_dir, b"/mnt/keys");
    fs.mkdir_all(&azure_dir);
    fs.set_dir_read_error(&azure_dir, FsIoError::PermissionDenied);
    fs.add_symlink(b"/h/u/proj_alias/to_key", b"/mnt/keys/absent_key");
    fs.add_symlink(b"/h/u/proj_sub/to_sub", b"/mnt/keys/sub");
    fs.add_symlink(b"/h/u/proj_pub/to_pub", b"/mnt/keys/id_rsa.pub");
    fs.mkdir_all(b"/tmp/pub/inner");
    fs.add_symlink(b"/h/u/lnk_root", b"/tmp/pub/inner");
    fs.add_symlink(b"/tmp/pub/.ssh/sub/to_key", b"/mnt/keys/absent_key");
    fs.mkdir_all(b"/tmp/pub2/inner");
    fs.add_symlink(b"/h/u/lnk_root2", b"/tmp/pub2/inner");
    fs.add_symlink(b"/tmp/pub2/.ssh/sub/to_pub", b"/mnt/keys/id_rsa.pub");
    let prot = default_build(&fs);
    assert!(
        prot.identity_gaps.iter().any(|g| {
            g.scope == GapScope::AnyTarget
                && !g.write_only
                && matches!(&g.reason, UnreadReason::UnresolvablePath { path } if path == &azure_dir)
        }),
        "expected AnyTarget gap for unlistable .azure, got {:?}",
        prot.identity_gaps
    );

    // Pure `check_target` (without `RootAliases`) finds NO hit on
    // `/mnt/keys/absent_key` or `/mnt/keys/sub` (it reports only the `AnyTarget`
    // gap `Unread`), proving the `HardDenyHit` comes ONLY from the alias
    // spelling and that `push_target_records` suppresses BOTH the incomplete
    // alias table and the `ProtectedSet` gap once the alias hits.
    for raw in [b"/mnt/keys/absent_key".as_slice(), b"/mnt/keys/sub"] {
        let t = literal(raw, AccessMode::Read, &fs);
        assert_eq!(
            check_target(&t, &prot, &mut ComputeBudget::with_default_limits())
                .unwrap()
                .outcome,
            PartOutcome::Unread(UnreadReason::UnresolvablePath {
                path: azure_dir.clone()
            }),
            "check_target alone must not hit for {:?}",
            String::from_utf8_lossy(raw)
        );
    }

    // Subject flow: absent key and existing subfolder under bind-mounted `.ssh`
    // both HardDeny via alias spelling with zero Unreads.
    let sub_absent = subject("/mnt/keys/absent_key", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny_path(&sub_absent.outcomes, &ssh_absent_expected),
        "{:?}",
        sub_absent.outcomes
    );
    assert!(
        !has_unread(&sub_absent.outcomes, |_| true),
        "{:?}",
        sub_absent.outcomes
    );

    let sub_dir = subject("/mnt/keys/sub", AccessMode::Read, &prot, &fs);
    assert!(
        has_hard_deny_path(&sub_dir.outcomes, &ssh_sub),
        "{:?}",
        sub_dir.outcomes
    );
    assert!(
        !has_unread(&sub_dir.outcomes, |_| true),
        "{:?}",
        sub_dir.outcomes
    );

    // Command flow (`cat /mnt/keys/absent_key`): HardDeny via alias, zero Unreads.
    let cmd = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b"/mnt/keys/absent_key")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny_path(&cmd.outcomes, &ssh_absent_expected),
        "{:?}",
        cmd.outcomes
    );
    assert!(!has_unread(&cmd.outcomes, |_| true), "{:?}", cmd.outcomes);

    // Negative controls in the same fixture: public `.pub` and read-only
    // `config` through the bind mount are not HardDenyHits, so the incomplete
    // alias table's Unread reason is preserved.
    for ordinary in ["/mnt/keys/id_rsa.pub", "/mnt/keys/config"] {
        let res = subject(ordinary, AccessMode::Read, &prot, &fs);
        assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);
        assert!(
            has_unread(&res.outcomes, |r| matches!(
                r,
                UnreadReason::UnresolvablePath { path } if path == &azure_dir
            )),
            "{ordinary}: {:?}",
            res.outcomes
        );
    }

    // 2. Pure incomplete alias table with zero `ProtectedSet::identity_gaps`:
    //    2a. `Canonicalizations` cap = 1 cuts off `RootAliases::roots`:
    //        pure `check_target` is Clear, alias HardDenyHit suppresses the
    //        incomplete-table Unread, while `/mnt/keys/config` keeps it.
    let mut cap_fs = FakeFs::new();
    cap_fs.add_file(&ssh_cfg);
    cap_fs.bind_dir(&ssh_dir, b"/mnt/keys");
    cap_fs.add_file(&aws_cred);
    cap_fs.mkdir_all(&gnupg_dir);
    let cap_prot = default_build(&cap_fs);
    assert!(cap_prot.identity_gaps.is_empty());

    let cap_absent_target = literal(b"/mnt/keys/absent_key", AccessMode::Read, &cap_fs);
    assert_eq!(
        check_target(
            &cap_absent_target,
            &cap_prot,
            &mut ComputeBudget::with_default_limits()
        )
        .unwrap()
        .outcome,
        PartOutcome::Clear
    );

    let cap_hit = resolve_subject_paths(
        &["/mnt/keys/absent_key".to_string()],
        None,
        false,
        AccessMode::Read,
        &cap_prot,
        &cap_fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 1),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny_path(&cap_hit.outcomes, &ssh_absent_expected),
        "{:?}",
        cap_hit.outcomes
    );
    assert!(
        !has_unread(&cap_hit.outcomes, |_| true),
        "{:?}",
        cap_hit.outcomes
    );

    let cap_cfg = resolve_subject_paths(
        &["/mnt/keys/config".to_string()],
        None,
        false,
        AccessMode::Read,
        &cap_prot,
        &cap_fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 1),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_any_hard_deny(&cap_cfg.outcomes));
    assert!(has_unread(&cap_cfg.outcomes, |r| matches!(
        r,
        UnreadReason::WalkCapReached(FsCap::Canonicalizations)
    )));

    //    2b. Clean `ProtectedSet` (`identity_gaps.is_empty()`) where `.azure`
    //        becomes unlistable only when `RootAliases` runs: pure
    //        `check_target` returns Clear on every bind-mounted target and
    //        followed link, while both direct checks and `check_recursive_root`'s
    //        followed-link walk emit the alias HardDenyHit with zero spurious
    //        Unreads.
    let mut post_fs = FakeFs::new();
    post_fs.mkdir_all(&ssh_sub);
    post_fs.add_file(&ssh_pub);
    post_fs.add_file(&ssh_cfg);
    post_fs.bind_dir(&ssh_dir, b"/mnt/keys");
    post_fs.mkdir_all(&azure_dir);
    post_fs.add_symlink(b"/h/u/proj_alias/to_key", b"/mnt/keys/absent_key");
    post_fs.add_symlink(b"/h/u/proj_pub/to_pub", b"/mnt/keys/id_rsa.pub");
    post_fs.mkdir_all(b"/tmp/pub/inner");
    post_fs.add_symlink(b"/h/u/lnk_root", b"/tmp/pub/inner");
    post_fs.add_symlink(b"/tmp/pub/.ssh/sub/to_key", b"/mnt/keys/absent_key");
    let post_prot = default_build(&post_fs);
    assert!(post_prot.identity_gaps.is_empty());
    post_fs.set_dir_read_error(&azure_dir, FsIoError::PermissionDenied);

    for raw in [
        b"/mnt/keys/absent_key".as_slice(),
        b"/mnt/keys/sub",
        b"/h/u/proj_alias/to_key",
        b"/tmp/pub/.ssh/sub/to_key",
    ] {
        let t = literal(raw, AccessMode::Read, &post_fs);
        assert_eq!(
            check_target(&t, &post_prot, &mut ComputeBudget::with_default_limits())
                .unwrap()
                .outcome,
            PartOutcome::Clear,
            "pure check_target with clean ProtectedSet must be Clear for {:?}",
            String::from_utf8_lossy(raw)
        );
    }
    let post_direct = subject(
        "/mnt/keys/absent_key",
        AccessMode::Read,
        &post_prot,
        &post_fs,
    );
    assert!(
        has_hard_deny_path(&post_direct.outcomes, &ssh_absent_expected),
        "{:?}",
        post_direct.outcomes
    );
    assert!(
        !has_unread(&post_direct.outcomes, |_| true),
        "{:?}",
        post_direct.outcomes
    );
    let post_cfg = subject("/mnt/keys/config", AccessMode::Read, &post_prot, &post_fs);
    assert!(!has_any_hard_deny(&post_cfg.outcomes));
    assert!(has_unread(&post_cfg.outcomes, |r| matches!(
        r,
        UnreadReason::UnresolvablePath { path } if path == &azure_dir
    )));

    // 3. Through `check_recursive_root`'s followed-link walk
    //    (`LinkPolicy { at_root: true, below_root: true }`).
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };

    // 3a. Ordinary roots: step 1 emits 1 Unread for the ordinary root itself;
    //     followed links whose HardDenyHit comes only from the alias spelling
    //     (`to_key` dangling, `to_sub` existing dir) emit HardDenyHit and NO
    //     additional Unread (total Unread count == 1), whereas `to_pub` emits
    //     a second Unread (total Unread count == 2).
    for (link_abs, root_rel, expected_path) in [
        (
            b"/h/u/proj_alias/to_key".as_slice(),
            b"proj_alias".as_slice(),
            ssh_absent_expected.as_slice(),
        ),
        (
            b"/h/u/proj_sub/to_sub".as_slice(),
            b"proj_sub".as_slice(),
            ssh_sub.as_slice(),
        ),
    ] {
        let link_target = literal(link_abs, AccessMode::Read, &fs);
        assert_eq!(
            check_target(
                &link_target,
                &prot,
                &mut ComputeBudget::with_default_limits()
            )
            .unwrap()
            .outcome,
            PartOutcome::Unread(UnreadReason::UnresolvablePath {
                path: azure_dir.clone()
            })
        );
        let rec = check_recursive_root(
            &literal(root_rel, AccessMode::Read, &fs),
            follow,
            &[],
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(
            has_hard_deny_path(&rec.outcomes, expected_path),
            "{:?}",
            rec.outcomes
        );
        assert_eq!(
            unread_count(&rec.outcomes),
            1,
            "followed alias HardDenyHit must not add an Unread beyond the ordinary root's own: {:?}",
            rec.outcomes
        );
    }

    let post_rec = check_recursive_root(
        &literal(b"proj_alias", AccessMode::Read, &post_fs),
        follow,
        &[],
        &post_prot,
        &post_fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_hard_deny_path(&post_rec.outcomes, &ssh_absent_expected),
        "{:?}",
        post_rec.outcomes
    );
    assert_eq!(
        unread_count(&post_rec.outcomes),
        1,
        "{:?}",
        post_rec.outcomes
    );

    let post_rec_pub = check_recursive_root(
        &literal(b"proj_pub", AccessMode::Read, &post_fs),
        follow,
        &[],
        &post_prot,
        &post_fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_any_hard_deny(&post_rec_pub.outcomes));
    assert_eq!(
        unread_count(&post_rec_pub.outcomes),
        2,
        "{:?}",
        post_rec_pub.outcomes
    );

    let rec_pub = check_recursive_root(
        &literal(b"proj_pub", AccessMode::Read, &fs),
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_any_hard_deny(&rec_pub.outcomes));
    assert_eq!(
        unread_count(&rec_pub.outcomes),
        2,
        "non-hard-deny followed link must keep the incomplete-table Unread: {:?}",
        rec_pub.outcomes
    );

    // 3b. Written hard-deny root resolving to an external folder holding the
    //     followed link (`lnk_root/../.ssh/sub` -> `/tmp/pub/.ssh/sub`): the
    //     root itself emits no Unread, the link target alone has no hit, and
    //     the entire `check_recursive_root` call emits the alias HardDenyHit
    //     with zero Unreads total (while the `.pub` link counterpart emits
    //     Unread).
    let ext_link = literal(b"/tmp/pub/.ssh/sub/to_key", AccessMode::Read, &fs);
    assert_eq!(
        check_target(&ext_link, &prot, &mut ComputeBudget::with_default_limits())
            .unwrap()
            .outcome,
        PartOutcome::Unread(UnreadReason::UnresolvablePath {
            path: azure_dir.clone()
        })
    );
    let written_root_hit = [b"lnk_root".as_slice(), b"..", b".ssh", b"sub"].join(&b'/');
    for (label, cur_prot, cur_fs) in [
        ("with_gap", &prot, &fs),
        ("clean_prot", &post_prot, &post_fs),
    ] {
        let rec_zero = check_recursive_root(
            &literal(&written_root_hit, AccessMode::Read, cur_fs),
            follow,
            &[],
            cur_prot,
            cur_fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        assert!(
            has_hard_deny_path(&rec_zero.outcomes, &ssh_absent_expected),
            "{label}: {:?}",
            rec_zero.outcomes
        );
        assert!(
            !has_unread(&rec_zero.outcomes, |_| true),
            "{label}: {:?}",
            rec_zero.outcomes
        );
    }

    let written_root_pub = [b"lnk_root2".as_slice(), b"..", b".ssh", b"sub"].join(&b'/');
    let rec_zero_pub = check_recursive_root(
        &literal(&written_root_pub, AccessMode::Read, &fs),
        follow,
        &[],
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_unread(&rec_zero_pub.outcomes, |r| matches!(
            r,
            UnreadReason::UnresolvablePath { path } if path == &azure_dir
        )),
        "{:?}",
        rec_zero_pub.outcomes
    );
}

#[test]
fn round13_ancestor_stats_cache_bound_and_hit_miss_parity() {
    use crate::policy::model::Hit;

    // Review 10, test gap for `RootAliases::ancestor_stats` (contract §5, §8;
    // review 9, finding 1): verify the 1,024-entry bound and that cache hits
    // and misses (both inside and past the 1,024-entry bound) produce the exact
    // same alias scans and path verdicts as a fresh `RootAliases` per call.
    let join_home = |parts: &[&[u8]]| -> Vec<u8> {
        let mut out = HOME.to_vec();
        for p in parts {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        out
    };
    let ssh_dir = join_home(&[b".ssh"]);
    let ssh_pub = join_home(&[b".ssh", b"id_rsa.pub"]);
    let chrome_dir = join_home(&[b".config", b"google-chrome"]);

    let mut fs = FakeFs::new();
    fs.add_file(&ssh_pub);
    fs.mkdir_all(&chrome_dir);

    const TOTAL_DIRS: usize = 1_100;
    for i in 0..TOTAL_DIRS {
        let dir = format!("/d{i:04}");
        match i {
            500 | 1050 => {
                fs.bind_dir(&ssh_dir, dir.as_bytes());
            }
            501 | 1051 => {
                fs.bind_dir(&chrome_dir, dir.as_bytes());
            }
            _ => {
                fs.add_file(format!("{dir}/f").as_bytes());
                fs.add_file(format!("{dir}/g").as_bytes());
            }
        }
    }
    fs.mkdir_all(b"/err_dir");
    fs.set_stat_error(b"/err_dir", FsIoError::PermissionDenied);

    let prot = build_protected_set(
        HOME,
        CWD,
        vec![],
        vec![],
        FoldRules::REV4,
        &fs,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();
    assert!(prot.identity_gaps.is_empty());

    // 1. Direct `RootAliases::scan`: fill all 1,024 cache entries (`d0000`..`d1023`)
    //    and continue past the bound (`d1024`..`d1099`), asserting every result
    //    matches a fresh `RootAliases::default()` per call.
    let mut cached = RootAliases::default();
    let mut initial_paths = Vec::with_capacity(TOTAL_DIRS);
    for i in 0..TOTAL_DIRS {
        let path = match i {
            500 | 1050 => format!("/d{i:04}/absent_key"),
            501 | 1051 => format!("/d{i:04}/Cookies"),
            _ => format!("/d{i:04}/f"),
        };
        let got = cached
            .scan(
                path.as_bytes(),
                &prot,
                &fs,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap();
        let fresh = RootAliases::default()
            .scan(
                path.as_bytes(),
                &prot,
                &fs,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap();
        assert_eq!(got.alias, fresh.alias, "initial alias mismatch for {path}");
        assert_eq!(
            got.unread, fresh.unread,
            "initial unread mismatch for {path}"
        );
        initial_paths.push(path);
    }

    // 2. Verify the exact 1,024-entry bound observably via `FsCaps::Stats`:
    //    - Cached plain dir (`d0000`, `d1023` = 1,024th entry) needs only 1
    //      stat (leaf only; proper ancestor is a cache hit).
    //    - Uncached plain dir (`d1024` = 1,025th entry) hits `Stats` cap at 1
    //      stat and succeeds at 2 stats (proper ancestor + leaf).
    //    - Cached alias dir (`d0500`) needs 0 stats (returns at proper ancestor).
    //    - Uncached alias dir (`d1050`) hits `Stats` cap at 0 stats and
    //      succeeds at 1 stat.
    for cached_plain in [b"/d0000/g".as_slice(), b"/d1023/g"] {
        let hit = cached
            .scan(
                cached_plain,
                &prot,
                &fs,
                &mut FsCaps::new(100, 100, 1, 100, 100),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap();
        assert_eq!(hit.alias, None);
        assert_eq!(hit.unread, None);
    }

    let miss_1stat = cached
        .scan(
            b"/d1024/g",
            &prot,
            &fs,
            &mut FsCaps::new(100, 100, 1, 100, 100),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(
        miss_1stat.unread,
        Some(UnreadReason::WalkCapReached(FsCap::Stats))
    );
    let miss_2stats = cached
        .scan(
            b"/d1024/g",
            &prot,
            &fs,
            &mut FsCaps::new(100, 100, 2, 100, 100),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(miss_2stats.alias, None);
    assert_eq!(miss_2stats.unread, None);

    let expected_ssh_other = join_home(&[b".ssh", b"other_key"]);
    let cached_alias_0stat = cached
        .scan(
            b"/d0500/other_key",
            &prot,
            &fs,
            &mut FsCaps::new(100, 100, 0, 100, 100),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(
        cached_alias_0stat.alias.as_deref(),
        Some(expected_ssh_other.as_slice())
    );
    assert_eq!(cached_alias_0stat.unread, None);

    let uncached_alias_0stat = cached
        .scan(
            b"/d1050/other_key",
            &prot,
            &fs,
            &mut FsCaps::new(100, 100, 0, 100, 100),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(
        uncached_alias_0stat.unread,
        Some(UnreadReason::WalkCapReached(FsCap::Stats))
    );
    let uncached_alias_1stat = cached
        .scan(
            b"/d1050/other_key",
            &prot,
            &fs,
            &mut FsCaps::new(100, 100, 1, 100, 100),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(
        uncached_alias_1stat.alias.as_deref(),
        Some(expected_ssh_other.as_slice())
    );
    assert_eq!(uncached_alias_1stat.unread, None);

    // Cache hits, cache misses, error ancestors, and absent ancestors all
    // match a fresh `RootAliases` per call.
    let probe_paths: &[&[u8]] = &[
        b"/d0000/g",
        b"/d0500/other_key",
        b"/d0500/id_rsa.pub",
        b"/d0501/Cookies",
        b"/d0501/Preferences",
        b"/d1023/g",
        b"/d1024/g",
        b"/d1050/other_key",
        b"/d1050/id_rsa.pub",
        b"/d1051/Cookies",
        b"/d1051/Preferences",
        b"/err_dir/f",
        b"/missing_dir/f",
    ];
    for &p in probe_paths {
        let got = cached
            .scan(
                p,
                &prot,
                &fs,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap();
        let fresh = RootAliases::default()
            .scan(
                p,
                &prot,
                &fs,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap();
        assert_eq!(
            got.alias,
            fresh.alias,
            "probe alias mismatch for {:?}",
            String::from_utf8_lossy(p)
        );
        assert_eq!(
            got.unread,
            fresh.unread,
            "probe unread mismatch for {:?}",
            String::from_utf8_lossy(p)
        );
    }

    // 3. End-to-end 1,100+ operands across distinct directories (plus repeat
    //    hits in cached dirs and repeat misses past 1,024) in a single
    //    `resolve_subject_paths` call and a single `resolve_command_targets`
    //    call: every operand gets the exact same verdict as a fresh
    //    `RootAliases` per call.
    let mut batch_paths = initial_paths;
    for extra in [
        "/d0000/g",
        "/d0500/other_key",
        "/d0500/id_rsa.pub",
        "/d0501/Preferences",
        "/d1023/g",
        "/d1024/g",
        "/d1050/other_key",
        "/d1050/id_rsa.pub",
        "/d1051/Preferences",
    ] {
        batch_paths.push(extra.to_string());
    }

    let mut subj_budget = ComputeBudget::with_default_limits();
    let batch_subj = resolve_subject_paths(
        &batch_paths,
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut subj_budget,
    )
    .expect("1,109 subject paths across distinct dirs fit default limits");
    assert!(!subj_budget.is_exhausted());

    let mut argv = Vec::with_capacity(batch_paths.len() + 1);
    argv.push(unquoted(b"cat"));
    for p in &batch_paths {
        argv.push(unquoted(p.as_bytes()));
    }
    let mut cmd_budget = ComputeBudget::with_default_limits();
    let batch_cmd = resolve_command_targets(
        &[unit(0, argv, vec![], Separator::Start, None)],
        &[reader_effects("cat", batch_paths.len() + 1)],
        HOME,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut cmd_budget,
    )
    .expect("1,109 command operands across distinct dirs fit default limits");
    assert!(!cmd_budget.is_exhausted());

    let normalize = |outcomes: &[PartResult], part: &PartId| -> Vec<PartOutcome> {
        outcomes
            .iter()
            .filter(|r| &r.part == part)
            .map(|r| match &r.outcome {
                PartOutcome::HardDenyHit(h) => PartOutcome::HardDenyHit(Hit {
                    part: PartId::SubjectPath { path_index: 0 },
                    ..h.clone()
                }),
                PartOutcome::StoreHit(h) => PartOutcome::StoreHit(Hit {
                    part: PartId::SubjectPath { path_index: 0 },
                    ..h.clone()
                }),
                other => other.clone(),
            })
            .collect()
    };

    for (idx, path) in batch_paths.iter().enumerate() {
        let fresh = subject(path, AccessMode::Read, &prot, &fs);
        let fresh_norm = normalize(&fresh.outcomes, &PartId::SubjectPath { path_index: 0 });
        let subj_norm = normalize(
            &batch_subj.outcomes,
            &PartId::SubjectPath { path_index: idx },
        );
        let cmd_norm = normalize(
            &batch_cmd.outcomes,
            &PartId::Operand {
                unit: UnitIndex(0),
                argv_index: idx + 1,
            },
        );
        assert_eq!(subj_norm, fresh_norm, "subject mismatch at {idx} ({path})");
        assert_eq!(cmd_norm, fresh_norm, "command mismatch at {idx} ({path})");

        let expect_hard_deny = matches!(
            path.as_str(),
            "/d0500/absent_key"
                | "/d0500/other_key"
                | "/d0501/Cookies"
                | "/d1050/absent_key"
                | "/d1050/other_key"
                | "/d1051/Cookies"
        );
        if expect_hard_deny {
            assert!(
                subj_norm.iter().any(|o| matches!(
                    o,
                    PartOutcome::HardDenyHit(h) if h.hard_deny_id == Some("credential-read")
                )),
                "expected HardDenyHit for {path}, got {subj_norm:?}"
            );
        } else {
            assert_eq!(
                subj_norm,
                vec![PartOutcome::Clear],
                "expected Clear for {path}, got {subj_norm:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 16. Rework Round 14 regressions (review round 11)
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn round14_read_dir_255_byte_name_peak_budget_and_cross_platform_parity() {
    use std::os::unix::ffi::OsStrExt;

    use crate::policy::model::{DirEntry, FileType};
    use crate::policy::v4::paths::resolver::DIR_STREAM_ALLOC;

    // Review 11, finding 1 & review 12, finding 1 (§8): a directory with a
    // single 255-byte name must exhaust `AllocationBudget` BEFORE `Dir::new`
    // or `dir.next()` can allocate transient buffers on non-Linux Unix,
    // succeed at the exact need, and permanently deduct the exact same total
    // allocation bytes (`path_conv + 256 + entries_bytes`) as Linux on every
    // volume.
    assert_eq!(DIR_STREAM_ALLOC, 256);

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let dir = root.join("long_name_dir");
    std::fs::create_dir(&dir).unwrap();
    let long_name = "a".repeat(255);
    assert_eq!(long_name.len(), 255);
    std::fs::write(dir.join(&long_name), b"x").unwrap();

    let dir_bytes = dir.as_os_str().as_bytes();
    let resolver = FsResolver::new();
    let path_conv = if dir_bytes.len() >= 256 {
        dir_bytes.len() + 1
    } else {
        0
    };
    let entries_bytes = 8 * std::mem::size_of::<DirEntry>() + long_name.len();
    let total_deducted = path_conv + 256 + entries_bytes;
    let peak = expected_dir_peak_headroom(&dir);
    let exact_need = total_deducted + peak;

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::MetadataExt;

        use crate::policy::v4::paths::resolver::{NAME_ALLOC_PEAK, dir_stream_peak_for_blksize};

        let blk = usize::try_from(std::fs::metadata(&dir).expect("stat dir").blksize())
            .expect("non-negative blksize");
        let stream_peak = dir_stream_peak_for_blksize(blk);

        // Non-Linux Unix tight budgets:
        // - `path_conv + 256` and `path_conv + stream_peak - 1`: Exhausted
        //   before `Dir::new`;
        // - `path_conv + stream_peak` and
        //   `path_conv + stream_peak + NAME_ALLOC_PEAK - 1`: `Dir::new` runs,
        //   Exhausted before 1st `dir.next()`;
        // - `total_deducted`: Exhausted;
        // - `exact_need - 1`: Exhausted 1 byte short of exact need.
        for tight in [
            path_conv + 256,
            path_conv + stream_peak - 1,
            path_conv + stream_peak,
            path_conv + stream_peak + NAME_ALLOC_PEAK - 1,
            total_deducted,
            exact_need - 1,
        ] {
            let mut b = ComputeBudget::new(1_000_000, tight);
            assert_eq!(
                resolver.read_dir(dir_bytes, &mut FsCaps::with_default_limits(), &mut b),
                Err(ResolveError::Exhausted(Exhausted {
                    reason: ExhaustReason::AllocationBudget
                })),
                "non-Linux Unix budget {tight} must exhaust AllocationBudget"
            );
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Linux `RawDir` uses a stack buffer with no per-entry `CString`, so
        // `peak == 0` and exact need is `total_deducted`.
        assert_eq!(peak, 0);
        for tight in [path_conv + 256, exact_need - 1] {
            let mut b = ComputeBudget::new(1_000_000, tight);
            assert_eq!(
                resolver.read_dir(dir_bytes, &mut FsCaps::with_default_limits(), &mut b),
                Err(ResolveError::Exhausted(Exhausted {
                    reason: ExhaustReason::AllocationBudget
                })),
                "Linux budget {tight} must exhaust AllocationBudget"
            );
        }
    }

    // Exact need succeeds on both Linux and non-Linux Unix and leaves `peak`
    // bytes unspent, so total deducted bytes match identically on every volume.
    let mut exact = ComputeBudget::new(1_000_000, exact_need);
    let entries = resolver
        .read_dir(dir_bytes, &mut FsCaps::with_default_limits(), &mut exact)
        .expect("exact need budget must succeed");
    assert_eq!(exact.remaining_alloc_bytes(), peak);
    assert_eq!(exact_need - exact.remaining_alloc_bytes(), total_deducted);
    assert_eq!(
        entries,
        vec![DirEntry {
            name: long_name.as_bytes().to_vec(),
            file_type: FileType::File,
        }]
    );

    // Cross-platform total-deduction parity on a generous budget.
    let start_alloc = 1_000_000usize;
    let mut parity = ComputeBudget::new(1_000_000, start_alloc);
    let got = resolver
        .read_dir(dir_bytes, &mut FsCaps::with_default_limits(), &mut parity)
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        start_alloc - parity.remaining_alloc_bytes(),
        total_deducted,
        "total deducted allocation bytes must match platform-independent formula"
    );
}

#[cfg(unix)]
fn count_open_fds_for_dir(target_dir: &std::path::Path) -> usize {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let target_md = std::fs::metadata(target_dir).expect("stat target dir");
        let target_dev = target_md.dev();
        let target_ino = target_md.ino();
        let rd = std::fs::read_dir("/proc/self/fd")
            .expect("expected /proc/self/fd to be readable on Linux");
        let paths: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).collect();
        let mut count = 0usize;
        for fd_path in paths {
            // Other test threads may close unrelated fds concurrently.
            if let Ok(md) = std::fs::metadata(&fd_path)
                && md.is_dir()
                && md.dev() == target_dev
                && md.ino() == target_ino
            {
                count += 1;
            }
        }
        count
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use rustix::fs::{FileType as RFileType, Mode, OFlags, fstat, open, stat};
        let target_st = stat(target_dir).expect("stat target dir");
        let rd = std::fs::read_dir("/dev/fd")
            .expect("expected /dev/fd to be readable on non-Linux Unix");
        // Collect fd names and close our `/dev/fd` stream before probing entries.
        let names: Vec<std::ffi::OsString> = rd.flatten().map(|e| e.file_name()).collect();
        let mut count = 0usize;
        for name in names {
            let Some(s) = name.to_str() else { continue };
            let Ok(num) = s.parse::<u32>() else { continue };
            if num <= 2 {
                continue;
            }
            let fd_path = format!("/dev/fd/{num}");
            if let Ok(dup_fd) = open(
                fd_path.as_str(),
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            ) && let Ok(st) = fstat(&dup_fd)
                && RFileType::from_raw_mode(st.st_mode) == RFileType::Directory
                && st.st_dev == target_st.st_dev
                && st.st_ino == target_st.st_ino
            {
                count += 1;
            }
        }
        count
    }
}

#[cfg(unix)]
#[test]
fn round14_read_dir_open_fd_count_before_during_and_after() {
    use std::os::unix::ffi::OsStrExt;

    use rustix::fs::{Mode, OFlags, open};

    use crate::policy::v4::paths::resolver::read_dir_unix_with_hooks;

    // Review 11, test gap 2: count open fds pointing to our unique tempdir
    // directory before, during, and after a real `FsResolver::read_dir`
    // listing, proving only 1 fd is held during iteration (so a second open or
    // extra dup would immediately show as 2) and 0 leak afterwards.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let dir = root.join("fd_count_dir");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("alpha"), b"1").unwrap();
    std::fs::write(dir.join("beta"), b"2").unwrap();

    // 1. Self-check the fd counter: 0 closed, 1 open, 2 opens (a second open
    //    shows clearly), 0 after dropping both.
    assert_eq!(count_open_fds_for_dir(&dir), 0);
    let probe1 = open(
        &dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    assert_eq!(count_open_fds_for_dir(&dir), 1);
    let probe2 = open(
        &dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    assert_eq!(count_open_fds_for_dir(&dir), 2);
    drop(probe2);
    drop(probe1);
    assert_eq!(count_open_fds_for_dir(&dir), 0);

    // 2. Real listing: 0 before, 1 on every iteration during, 0 after.
    let dir_bytes = dir.as_os_str().as_bytes();
    let before = count_open_fds_for_dir(&dir);
    assert_eq!(before, 0);

    let mut during = Vec::new();
    let mut entries = read_dir_unix_with_hooks(
        dir_bytes,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
        || {},
        || during.push(count_open_fds_for_dir(&dir)),
    )
    .expect("read_dir succeeds");
    let after = count_open_fds_for_dir(&dir);

    assert_eq!(after, 0);
    assert!(
        during.len() >= 3,
        "expected at least 2 entry reads plus EOF probe, got {during:?}"
    );
    assert!(
        during.iter().all(|&c| c == 1),
        "expected exactly 1 open fd during listing (no second open or dup), got {during:?}"
    );
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].name, b"alpha");
    assert_eq!(entries[1].name, b"beta");

    // 3. Early failure mid-listing (`EntriesRead` cap = 1) must not leak an fd.
    let err = read_dir_unix_with_hooks(
        dir_bytes,
        &mut FsCaps::new(1, 10, 10, 10, 10),
        &mut ComputeBudget::with_default_limits(),
        || {},
        || {},
    );
    assert_eq!(
        err,
        Err(ResolveError::CapReached(CapReached {
            cap: FsCap::EntriesRead
        }))
    );
    assert_eq!(count_open_fds_for_dir(&dir), 0);
}

#[cfg(unix)]
#[test]
fn round14_removed_dir_between_open_and_read_preserves_verdict() {
    use std::cell::Cell;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    use crate::policy::model::{DirEntry, PathMetadata};
    use crate::policy::v4::paths::resolver::read_dir_unix_with_hooks;

    // Review 11, test gap 3 (contract §2 "Time", §5): removing an empty
    // directory between `open` and reading must yield either an empty listing
    // (Linux `RawDir` and macOS APFS `fdopendir`+`readdir`) or `NotFound`
    // (pre-round-13 `Dir::read_from`'s `openat(fd, ".")` on an unlinked dir),
    // never `ResolveError::Io(_)`. Above all, `check_recursive_root` (and
    // `expand_shell_glob`) must produce the exact same verdict under all three
    // behaviours.
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();

    // 1. Direct real-FS `read_dir` with `rmdir` firing right after `open`.
    let vanish = fake_home.join("vanish_direct");
    std::fs::create_dir(&vanish).unwrap();
    let vanish_bytes = vanish.as_os_str().as_bytes().to_vec();
    let removed_once = Cell::new(false);
    let direct_res = read_dir_unix_with_hooks(
        &vanish_bytes,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
        || {
            if !removed_once.replace(true) {
                std::fs::remove_dir(&vanish).expect("rmdir empty dir after open");
            }
        },
        || {},
    );
    assert!(removed_once.get());
    assert!(!vanish.exists());
    assert!(
        matches!(&direct_res, Ok(v) if v.is_empty())
            || matches!(&direct_res, Err(ResolveError::NotFound)),
        "removed-after-open dir must return empty listing or NotFound, never Io: {direct_res:?}"
    );

    // 2. Wrapper resolver that intercepts `read_dir` on one target dir with
    //    either (a) empty listing `Ok(vec![])`, (b) `Err(NotFound)` (the
    //    pre-round-13 `Dir::read_from` outcome), or (c) the real OS
    //    remove-between-open-and-read path.
    enum InterceptMode {
        EmptyListing,
        NotFound,
        RealRemoveAfterOpen {
            path: PathBuf,
            remove_on_call: usize,
            calls: Cell<usize>,
        },
    }
    struct InterceptResolver<'a> {
        inner: &'a dyn PathResolver,
        target_dir: Vec<u8>,
        mode: InterceptMode,
    }
    impl PathResolver for InterceptResolver<'_> {
        fn stat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.inner.stat(path, caps, budget)
        }
        fn lstat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.inner.lstat(path, caps, budget)
        }
        fn read_link(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.inner.read_link(path, caps, budget)
        }
        fn canonicalize(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.inner.canonicalize(path, caps, budget)
        }
        fn read_dir(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<DirEntry>, ResolveError> {
            if path == self.target_dir.as_slice() {
                match &self.mode {
                    InterceptMode::EmptyListing => {
                        caps.charge_dir_open()?;
                        budget.charge(path.len().max(1) as u64)?;
                        return Ok(Vec::new());
                    }
                    InterceptMode::NotFound => {
                        caps.charge_dir_open()?;
                        budget.charge(path.len().max(1) as u64)?;
                        return Err(ResolveError::NotFound);
                    }
                    InterceptMode::RealRemoveAfterOpen {
                        path: dir_path,
                        remove_on_call,
                        calls,
                    } => {
                        let idx = calls.get();
                        calls.set(idx + 1);
                        return read_dir_unix_with_hooks(
                            path,
                            caps,
                            budget,
                            || {
                                if idx == *remove_on_call {
                                    std::fs::remove_dir(dir_path)
                                        .expect("rmdir empty root after open");
                                }
                            },
                            || {},
                        );
                    }
                }
            }
            self.inner.read_dir(path, caps, budget)
        }
    }

    let real = FsResolver::new();
    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };
    let filter_rs = SearchFilter {
        dialect: FilterDialect::RgGlob,
        pattern: unquoted(b"*.rs"),
        case_insensitive: false,
        argv_index: Some(1),
    };
    let filter_msal = SearchFilter {
        dialect: FilterDialect::SearchGlob,
        pattern: unquoted(b"msal*"),
        case_insensitive: false,
        argv_index: None,
    };

    // Helper: run `check_recursive_root` under all three modes on a fresh
    // empty directory under `fake_home` and assert identical `RecursiveRootResult`.
    let assert_recursive_parity = |rel: &str, filters: &[SearchFilter], remove_on_call: usize| {
        let dir = fake_home.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        let dir_bytes = dir.as_os_str().as_bytes().to_vec();
        let prot = build_protected_set(
            &home_bytes,
            &home_bytes,
            vec![],
            vec![],
            FoldRules::REV4,
            &real,
            &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
            &mut ComputeBudget::new(u64::MAX, usize::MAX),
        )
        .unwrap();
        let target = resolve_literal(
            &dir_bytes,
            &home_bytes,
            &home_bytes,
            TargetOrigin::SubjectPath { path_index: 0 },
            AccessMode::Read,
            &real,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();

        let run_mode = |mode: InterceptMode| {
            let r = InterceptResolver {
                inner: &real,
                target_dir: dir_bytes.clone(),
                mode,
            };
            check_recursive_root(
                &target,
                follow,
                filters,
                &prot,
                &r,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::with_default_limits(),
            )
            .unwrap()
        };

        let empty_verdict = run_mode(InterceptMode::EmptyListing);
        let not_found_verdict = run_mode(InterceptMode::NotFound);
        let real_removed_verdict = run_mode(InterceptMode::RealRemoveAfterOpen {
            path: dir.clone(),
            remove_on_call,
            calls: Cell::new(0),
        });
        assert!(!dir.exists(), "{rel} must have been removed after open");
        assert_eq!(
            empty_verdict, not_found_verdict,
            "{rel}: empty listing and NotFound must give identical recursive-root verdict"
        );
        assert_eq!(
            real_removed_verdict, not_found_verdict,
            "{rel}: real removed-after-open verdict must match pre-round-13 NotFound verdict"
        );
        real_removed_verdict
    };

    // 2a. Ordinary recursive root (no filter and with filter): Clear, no Unread.
    let ord = assert_recursive_parity("proj_plain", &[], 0);
    assert!(all_clear(&ord.outcomes), "{:?}", ord.outcomes);
    let ord_filt = assert_recursive_parity("proj_filt", std::slice::from_ref(&filter_rs), 0);
    assert!(all_clear(&ord_filt.outcomes), "{:?}", ord_filt.outcomes);

    // 2b. Empty `~/.azure` with `msal*` filter: StoreHit (probe + root), no Unread
    //     (removed during `RootAliases` on call 0, and during the recursive walk on call 1).
    for remove_on_call in [0usize, 1] {
        let azure =
            assert_recursive_parity(".azure", std::slice::from_ref(&filter_msal), remove_on_call);
        assert!(has_store_hit(&azure.outcomes), "{:?}", azure.outcomes);
        assert!(!has_any_hard_deny(&azure.outcomes), "{:?}", azure.outcomes);
        assert!(
            !has_unread(&azure.outcomes, |_| true),
            "{:?}",
            azure.outcomes
        );
    }

    // 2c. Empty `~/.ssh` root: StoreHit("ssh-dir"), no HardDenyHit, no Unread
    //     (removed during `RootAliases::push_ssh_members` on call 0, and during
    //     S8's `scan_ssh_dir` walk on call 1).
    for remove_on_call in [0usize, 1] {
        let ssh = assert_recursive_parity(".ssh", &[], remove_on_call);
        assert!(has_store_hit(&ssh.outcomes), "{:?}", ssh.outcomes);
        assert!(!has_any_hard_deny(&ssh.outcomes), "{:?}", ssh.outcomes);
        assert!(!has_unread(&ssh.outcomes, |_| true), "{:?}", ssh.outcomes);
    }

    // 3. `expand_shell_glob` on a removed-after-open dir: empty listing and
    //    NotFound both fall back to the literal word with zero Unreads.
    let glob_dir = fake_home.join("glob_vanish");
    std::fs::create_dir(&glob_dir).unwrap();
    let glob_dir_bytes = glob_dir.as_os_str().as_bytes().to_vec();
    let pat = unquoted(b"glob_vanish/*");
    let exp_empty = expand_shell_glob(
        &pat,
        &home_bytes,
        &home_bytes,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &InterceptResolver {
            inner: &real,
            target_dir: glob_dir_bytes.clone(),
            mode: InterceptMode::EmptyListing,
        },
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    let exp_not_found = expand_shell_glob(
        &pat,
        &home_bytes,
        &home_bytes,
        PartId::Operand {
            unit: UnitIndex(0),
            argv_index: 1,
        },
        AccessMode::Read,
        &InterceptResolver {
            inner: &real,
            target_dir: glob_dir_bytes,
            mode: InterceptMode::NotFound,
        },
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert_eq!(exp_empty, exp_not_found);
    assert!(exp_empty.unread.is_empty());
}

#[test]
fn round14_target_with_any_target_gap_and_incomplete_alias_table_keeps_both_reasons() {
    // Review 11, test gap 4 (contract §1, §5; `model.rs` `CallOutcome` and
    // `ProtectedSet::identity_gaps`; D-144): when a target has BOTH an
    // applicable `AnyTarget` gap (`R1`) in `ProtectedSet::identity_gaps` AND
    // an incomplete `RootAliases` table with a distinct reason (`R2`), BOTH
    // reasons for doubt are kept (so neither D-144's gap reason nor the alias
    // table's reason is silently dropped), while identical reasons (`R1 == R2`)
    // are deduplicated and a `HardDenyHit` suppresses both.
    let join_home = |parts: &[&[u8]]| -> Vec<u8> {
        let mut out = HOME.to_vec();
        for p in parts {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        out
    };
    let ssh_dir = join_home(&[b".ssh"]);
    let aws_cred = join_home(&[b".aws", b"credentials"]);
    let netrc = join_home(&[b".netrc"]);
    let pypirc = join_home(&[b".pypirc"]);
    let proj_readme = join_home(&[b"proj", b"readme"]);

    // 1. Distinct reasons: `build_protected_set` records an `AnyTarget` gap
    //    `R1 = UnresolvablePath("~/.aws/credentials")` (stat PermissionDenied),
    //    while `RootAliases` hits the `DirOpens` cap = 0 listing `~/.ssh`
    //    (`R2 = WalkCapReached(FsCap::DirOpens)`), before it stats anything.
    //    Its caps are its own (M2S1-06 round 4, finding 3); the plain targets
    //    below open no folder.
    let mut fs = FakeFs::new();
    fs.mkdir_all(&ssh_dir);
    fs.add_file(&aws_cred);
    fs.set_stat_error(&aws_cred, FsIoError::PermissionDenied);
    fs.add_file(&netrc);
    fs.add_file(&pypirc);
    fs.add_file(&proj_readme);

    let prot = default_build(&fs);
    let r1 = UnreadReason::UnresolvablePath {
        path: aws_cred.clone(),
    };
    let r2 = UnreadReason::WalkCapReached(FsCap::DirOpens);
    assert_eq!(
        prot.identity_gaps,
        vec![IdentityGap {
            reason: r1.clone(),
            scope: GapScope::AnyTarget,
            write_only: false,
        }]
    );

    // Pure `check_target` reports D-144's `AnyTarget` gap reason `R1`.
    let readme_target = literal(&proj_readme, AccessMode::Read, &fs);
    assert_eq!(
        check_target(
            &readme_target,
            &prot,
            &mut ComputeBudget::with_default_limits()
        )
        .unwrap()
        .outcome,
        PartOutcome::Unread(r1.clone())
    );

    // Subject flow on ordinary target `proj/readme`: keeps BOTH `R1` and `R2`.
    let subj = resolve_subject_paths(
        &["proj/readme".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 0, 1000, 1000, 1000),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(!has_any_hard_deny(&subj.outcomes), "{:?}", subj.outcomes);
    assert!(
        has_unread(&subj.outcomes, |r| r == &r1),
        "must retain D-144 AnyTarget gap reason R1: {:?}",
        subj.outcomes
    );
    assert!(
        has_unread(&subj.outcomes, |r| r == &r2),
        "must retain incomplete alias table reason R2: {:?}",
        subj.outcomes
    );

    // Store target `.pypirc`: keeps StoreHit AND both `R1` and `R2`.
    let store = resolve_subject_paths(
        &[".pypirc".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 0, 1000, 1000, 1000),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_store_hit(&store.outcomes), "{:?}", store.outcomes);
    assert!(
        has_unread(&store.outcomes, |r| r == &r1),
        "{:?}",
        store.outcomes
    );
    assert!(
        has_unread(&store.outcomes, |r| r == &r2),
        "{:?}",
        store.outcomes
    );

    // Hard-deny target `.netrc`: HardDenyHit suppresses both `R1` and `R2`.
    let hard = resolve_subject_paths(
        &[".netrc".to_string()],
        None,
        false,
        AccessMode::Read,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 0, 1000, 1000, 1000),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&hard.outcomes, "credential-read"));
    assert!(!has_unread(&hard.outcomes, |_| true), "{:?}", hard.outcomes);

    // Command flow (`cat proj/readme`): keeps BOTH `R1` and `R2`.
    let cmd = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b"proj/readme")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot,
        &fs,
        &mut FsCaps::new(1000, 0, 1000, 1000, 1000),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_unread(&cmd.outcomes, |r| r == &r1),
        "{:?}",
        cmd.outcomes
    );
    assert!(
        has_unread(&cmd.outcomes, |r| r == &r2),
        "{:?}",
        cmd.outcomes
    );

    // Recursive root (`proj`): keeps BOTH `R1` and `R2`.
    let rec = check_recursive_root(
        &literal(b"proj", AccessMode::Read, &fs),
        LinkPolicy::default(),
        &[],
        &prot,
        &fs,
        &mut FsCaps::new(1000, 1000, 1000, 1000, 0),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(
        has_unread(&rec.outcomes, |r| r == &r1),
        "{:?}",
        rec.outcomes
    );
    assert!(
        has_unread(&rec.outcomes, |r| r
            == &UnreadReason::WalkCapReached(FsCap::Canonicalizations)),
        "{:?}",
        rec.outcomes
    );

    // 2. Identical reasons (`R1 == R2`): unlistable `~/.ssh` produces the same
    //    reason in both `ProtectedSet::identity_gaps` and `RootAliases::incomplete`;
    //    emitted once (deduplicated) rather than duplicated.
    let mut same_fs = FakeFs::new();
    same_fs.mkdir_all(&ssh_dir);
    same_fs.set_dir_read_error(&ssh_dir, FsIoError::PermissionDenied);
    same_fs.add_file(&proj_readme);
    let same_prot = default_build(&same_fs);
    let same_res = subject("proj/readme", AccessMode::Read, &same_prot, &same_fs);
    let same_unreads: Vec<&PartResult> = same_res
        .outcomes
        .iter()
        .filter(|r| matches!(r.outcome, PartOutcome::Unread(_)))
        .collect();
    assert_eq!(
        same_unreads,
        vec![&PartResult {
            part: PartId::SubjectPath { path_index: 0 },
            outcome: PartOutcome::Unread(UnreadReason::UnresolvablePath { path: ssh_dir }),
        }]
    );
}

// ---------------------------------------------------------------------------
// 17. Rework Round 15 regressions (review round 12)
// ---------------------------------------------------------------------------

#[test]
fn round15_read_dir_literal_constants_and_stream_charge_bounds() {
    use crate::policy::v4::paths::resolver::{DIR_STREAM_ALLOC, DIR_STREAM_OVERHEAD};

    // Review 12: assert literal constants (not tautologically against
    // themselves) so any accidental reduction fails a test. `DIR_STREAM_ALLOC`
    // deducts only `DIR_STREAM_OVERHEAD` (256 bytes); the entire transient
    // `dd_buf` is enforced via peak headroom so 1,024 `DirOpens` + 4,096
    // operands never exhaust the 8 MiB budget before `DirOpens`.
    assert_eq!(DIR_STREAM_OVERHEAD, 256);
    assert_eq!(DIR_STREAM_ALLOC, 256);
    assert_eq!(DIR_STREAM_ALLOC, DIR_STREAM_OVERHEAD);

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use crate::policy::v4::paths::resolver::{
            DIR_STREAM_MAX_BLKSIZE, DIR_STREAM_PEAK_FLOOR, MAX_D_NAME_BUF, NAME_ALLOC_PEAK,
            NAME_COMPUTE_PEAK, charge_dir_stream, dir_stream_peak_for_blksize,
        };

        assert_eq!(DIR_STREAM_PEAK_FLOOR, 65_536);
        assert_eq!(DIR_STREAM_MAX_BLKSIZE, 1_048_576);
        const {
            assert!(DIR_STREAM_PEAK_FLOOR >= 16_384);
            assert!(DIR_STREAM_PEAK_FLOOR > MAX_D_NAME_BUF);
            assert!(DIR_STREAM_PEAK_FLOOR > DIR_STREAM_ALLOC);
            assert!(NAME_ALLOC_PEAK > MAX_D_NAME_BUF);
        }

        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            assert_eq!(MAX_D_NAME_BUF, 1_024);
            assert_eq!(NAME_ALLOC_PEAK, 1_088);
            assert_eq!(NAME_COMPUTE_PEAK, 1_024);
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            assert_eq!(MAX_D_NAME_BUF, 256);
            assert_eq!(NAME_ALLOC_PEAK, 320);
            assert_eq!(NAME_COMPUTE_PEAK, 256);
        }

        // Peak sizing: small volumes (0..=64 KiB) floor at 64 KiB + 256;
        // larger volumes scale up to 1 MiB + 256.
        assert_eq!(dir_stream_peak_for_blksize(0), 65_792);
        assert_eq!(dir_stream_peak_for_blksize(1_024), 65_792);
        assert_eq!(dir_stream_peak_for_blksize(4_096), 65_792);
        assert_eq!(dir_stream_peak_for_blksize(16_384), 65_792);
        assert_eq!(dir_stream_peak_for_blksize(65_536), 65_792);
        assert_eq!(dir_stream_peak_for_blksize(131_072), 131_328);
        assert_eq!(dir_stream_peak_for_blksize(1_048_576), 1_048_832);

        // 128 KiB blksize: deducts ONLY `DIR_STREAM_ALLOC` (256 bytes), not
        // 131,328; budget below peak (131,327) exhausts `AllocationBudget`.
        let mut generous = ComputeBudget::new(1_000_000, 1_000_000);
        let extra_128k = charge_dir_stream(131_072i64, &mut generous).unwrap();
        assert_eq!(extra_128k, 131_072);
        assert_eq!(1_000_000 - generous.remaining_alloc_bytes(), 256);

        let mut below_128k = ComputeBudget::new(1_000_000, 131_327);
        assert_eq!(
            charge_dir_stream(131_072i64, &mut below_128k),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );

        let mut exact_128k = ComputeBudget::new(1_000_000, 131_328);
        assert_eq!(charge_dir_stream(131_072i64, &mut exact_128k), Ok(131_072));
        assert_eq!(exact_128k.remaining_alloc_bytes(), 131_072);

        // 4 KiB volume: floored peak (65,792) is enforced before `Dir::new`,
        // while deduction stays 256.
        let mut below_4k = ComputeBudget::new(1_000_000, 65_791);
        assert_eq!(
            charge_dir_stream(4_096i64, &mut below_4k),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        let mut exact_4k = ComputeBudget::new(1_000_000, 65_792);
        assert_eq!(charge_dir_stream(4_096i64, &mut exact_4k), Ok(65_536));
        assert_eq!(exact_4k.remaining_alloc_bytes(), 65_536);

        // 1 MiB (max valid blksize): peak 1,048,832 enforced, deducts 256.
        let mut below_1m = ComputeBudget::new(1_000_000, 1_048_831);
        assert_eq!(
            charge_dir_stream(1_048_576i64, &mut below_1m),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        let mut exact_1m = ComputeBudget::new(1_000_000, 1_048_832);
        assert_eq!(
            charge_dir_stream(1_048_576i64, &mut exact_1m),
            Ok(1_048_576)
        );
        assert_eq!(exact_1m.remaining_alloc_bytes(), 1_048_576);

        // Negative and absurd (> 1 MiB) block sizes stay `Io(Other)` (Unread),
        // never allocating and never exhausting `budget`.
        for bad in [-1i64, -4_096, i64::MIN, 1_048_577, 16 * 1_048_576, i64::MAX] {
            let mut b = ComputeBudget::new(1_000_000, 1_000_000);
            assert_eq!(
                charge_dir_stream(bad, &mut b),
                Err(ResolveError::Io(FsIoError::Other)),
                "blksize {bad} must map to Io(Other)"
            );
            assert!(!b.is_exhausted());
            assert_eq!(b.remaining_alloc_bytes(), 1_000_000);
        }
        let mut b_i32 = ComputeBudget::new(1_000_000, 1_000_000);
        assert_eq!(
            charge_dir_stream(-1i32, &mut b_i32),
            Err(ResolveError::Io(FsIoError::Other))
        );
        let mut b_usize = ComputeBudget::new(1_000_000, 1_000_000);
        assert_eq!(
            charge_dir_stream(usize::MAX, &mut b_usize),
            Err(ResolveError::Io(FsIoError::Other))
        );
    }
}

#[cfg(unix)]
#[test]
fn round15_read_dir_large_blksize_100_dir_walk_and_call_level_worst_case() {
    use std::os::unix::ffi::OsStrExt;

    use crate::policy::model::{DirEntry, PathMetadata};

    // Review 12, finding 1 (§2, §8):
    // 1. A real-FS recursive walk (`rg -L` link policy) over 100 directories
    //    at a large `st_blksize` (128 KiB and 1 MiB) must end `Clear` (or
    //    `Unread(DirOpens)` when capped), NEVER `Exhausted`.
    // 2. Call-level worst case: 4,096 operands plus 1,024 `DirOpens` under
    //    default limits (`FsCaps::with_default_limits` and
    //    `ComputeBudget::with_default_limits`) across 4 KiB, 128 KiB, and
    //    1 MiB volumes (both subject + recursive root and a single compound
    //    `cat ...; rg pat /walk` call) ends at `Unread(DirOpens)`, NEVER
    //    `Exhausted`, with identical permanent allocation totals.
    let tmp = tempfile::tempdir().expect("tempdir");
    let fake_home = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let home_bytes = fake_home.as_os_str().as_bytes().to_vec();
    let proj = fake_home.join("proj");
    std::fs::create_dir(&proj).unwrap();
    for i in 0..100usize {
        let sub = proj.join(format!("d{i:02}"));
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("f.txt"), b"x").unwrap();
    }
    let proj_bytes = proj.as_os_str().as_bytes().to_vec();

    struct LargeBlksizeFsResolver {
        inner: FsResolver,
        blksize: i64,
    }
    impl PathResolver for LargeBlksizeFsResolver {
        fn stat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.inner.stat(path, caps, budget)
        }
        fn lstat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.inner.lstat(path, caps, budget)
        }
        fn read_link(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.inner.read_link(path, caps, budget)
        }
        fn canonicalize(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.inner.canonicalize(path, caps, budget)
        }
        fn read_dir(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<DirEntry>, ResolveError> {
            #[cfg(target_os = "linux")]
            {
                let _ = self.blksize;
                self.inner.read_dir(path, caps, budget)
            }
            #[cfg(all(unix, not(target_os = "linux")))]
            {
                crate::policy::v4::paths::resolver::read_dir_unix_with_blksize_override(
                    path,
                    caps,
                    budget,
                    self.blksize,
                    || {},
                    || {},
                )
            }
        }
    }

    let real = FsResolver::new();
    let prot = build_protected_set(
        &home_bytes,
        &home_bytes,
        vec![],
        vec![],
        FoldRules::REV4,
        &real,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();
    let target = resolve_literal(
        &proj_bytes,
        &home_bytes,
        &home_bytes,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &real,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();

    let follow = LinkPolicy {
        at_root: true,
        below_root: true,
    };

    // 1a. Both 128 KiB (would have exhausted on dir #64 before round 15) and
    //     1 MiB (would have exhausted on dir #8 before round 15) complete all
    //     100 subdirectories cleanly as `Clear`.
    for blksize in [131_072i64, 1_048_576i64] {
        let wrapped = LargeBlksizeFsResolver {
            inner: real,
            blksize,
        };
        let mut caps = FsCaps::with_default_limits();
        let mut budget = ComputeBudget::with_default_limits();
        let res = check_recursive_root(
            &target,
            follow,
            &[],
            &prot,
            &wrapped,
            &mut caps,
            &mut budget,
        )
        .expect("100-dir walk at large blksize must not exhaust");
        assert!(
            all_clear(&res.outcomes),
            "blksize {blksize}: expected Clear, got {:?}",
            res.outcomes
        );
        assert!(!budget.is_exhausted());
    }

    // 1b. With `DirOpens` capped at 50 on the 100-dir tree at 128 KiB, ends
    //     `Unread(WalkCapReached(DirOpens))`, never `Exhausted`.
    let wrapped_128k = LargeBlksizeFsResolver {
        inner: real,
        blksize: 131_072,
    };
    let mut capped_budget = ComputeBudget::with_default_limits();
    let capped = check_recursive_root(
        &target,
        follow,
        &[],
        &prot,
        &wrapped_128k,
        &mut FsCaps::new(16_384, 50, 16_384, 1_024, 4_096),
        &mut capped_budget,
    )
    .expect("capped 100-dir walk must return Unread(DirOpens), not Exhausted");
    assert!(
        has_unread(&capped.outcomes, |r| matches!(
            r,
            UnreadReason::WalkCapReached(FsCap::DirOpens)
        )),
        "{:?}",
        capped.outcomes
    );
    assert!(
        !capped
            .outcomes
            .iter()
            .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_))),
        "{:?}",
        capped.outcomes
    );
    assert!(!capped_budget.is_exhausted());

    // 1c. Verify non-Linux Unix `read_dir_unix_with_blksize_override` actually
    //     obeys the injected `st_blksize` (128 KiB and 1 MiB peaks enforced
    //     before `Dir::new`, yet only 256 bytes permanently deducted).
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use crate::policy::v4::paths::resolver::read_dir_unix_with_blksize_override;

        let one_sub = proj.join("d00");
        let one_sub_bytes = one_sub.as_os_str().as_bytes();
        let path_conv = if one_sub_bytes.len() >= 256 {
            one_sub_bytes.len() + 1
        } else {
            0
        };
        let entries_bytes = 8 * std::mem::size_of::<DirEntry>() + b"f.txt".len();

        for (blk, peak) in [(131_072i64, 131_328usize), (1_048_576i64, 1_048_832usize)] {
            let mut iter_calls = 0usize;
            let mut below = ComputeBudget::new(1_000_000, path_conv + peak - 1);
            assert_eq!(
                read_dir_unix_with_blksize_override(
                    one_sub_bytes,
                    &mut FsCaps::with_default_limits(),
                    &mut below,
                    blk,
                    || {},
                    || iter_calls += 1,
                ),
                Err(ResolveError::Exhausted(Exhausted {
                    reason: ExhaustReason::AllocationBudget
                })),
                "blksize {blk}: budget below peak {peak} must exhaust before Dir::new"
            );
            assert_eq!(iter_calls, 0);

            let start_alloc = 2_000_000usize;
            let mut generous = ComputeBudget::new(1_000_000, start_alloc);
            let got = read_dir_unix_with_blksize_override(
                one_sub_bytes,
                &mut FsCaps::with_default_limits(),
                &mut generous,
                blk,
                || {},
                || {},
            )
            .unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(
                start_alloc - generous.remaining_alloc_bytes(),
                path_conv + 256 + entries_bytes,
                "blksize {blk}: permanent deduction must equal Linux's (256 + entries)"
            );
        }
    }

    // 2. Call-level worst case: 4,096 single-component operands + 1,024
    //    `DirOpens` (each opening a real directory across 4 KiB, 128 KiB, and
    //    1 MiB `st_blksize` on non-Linux Unix / `RawDir` on Linux) sharing ONE
    //    default `FsCaps` and ONE default `ComputeBudget` must end at
    //    `Unread(DirOpens)`, never `Exhausted`, with identical permanent
    //    allocation totals at every `st_blksize`.
    let real_empty = fake_home.join("real_empty_leaf");
    std::fs::create_dir(&real_empty).unwrap();
    let real_empty_bytes = real_empty.as_os_str().as_bytes().to_vec();

    let mut fake = FakeFs::new();
    let n_ops = limits::FS_MAX_CANONICALIZATIONS;
    let mut op_names = Vec::with_capacity(n_ops);
    for i in 0..n_ops {
        let name = format!("f{i:04}");
        fake.add_file(format!("/{name}").as_bytes());
        op_names.push(name);
    }
    for i in 0..=limits::FS_MAX_DIR_OPENS {
        fake.mkdir_all(format!("/walk/d{i:04}").as_bytes());
    }

    struct WorstCaseResolver<'a> {
        fake: &'a FakeFs,
        real_empty: &'a [u8],
        blksize: i64,
    }
    impl PathResolver for WorstCaseResolver<'_> {
        fn stat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.fake.stat(path, caps, budget)
        }
        fn lstat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.fake.lstat(path, caps, budget)
        }
        fn read_link(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.fake.read_link(path, caps, budget)
        }
        fn canonicalize(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            let out = self.fake.canonicalize(path, caps, budget)?;
            #[cfg(all(unix, not(target_os = "linux")))]
            {
                use crate::policy::v4::paths::resolver::{
                    FALLBACK_CANON_OVERHEAD, FALLBACK_CANON_PEAK,
                };
                if budget.remaining_alloc_bytes() < FALLBACK_CANON_PEAK {
                    budget.charge_alloc(FALLBACK_CANON_PEAK)?;
                }
                budget.charge_alloc(FALLBACK_CANON_OVERHEAD)?;
            }
            Ok(out)
        }
        fn read_dir(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<DirEntry>, ResolveError> {
            if path.starts_with(b"/walk/d") {
                #[cfg(target_os = "linux")]
                {
                    let _ = self.blksize;
                    return FsResolver::new().read_dir(self.real_empty, caps, budget);
                }
                #[cfg(all(unix, not(target_os = "linux")))]
                {
                    return crate::policy::v4::paths::resolver::read_dir_unix_with_blksize_override(
                        self.real_empty,
                        caps,
                        budget,
                        self.blksize,
                        || {},
                        || {},
                    );
                }
            }
            let entries = self.fake.read_dir(path, caps, budget)?;
            #[cfg(target_os = "linux")]
            {
                let _ = self.blksize;
                budget.charge_alloc(crate::policy::v4::paths::resolver::DIR_STREAM_ALLOC)?;
            }
            #[cfg(all(unix, not(target_os = "linux")))]
            {
                let _ =
                    crate::policy::v4::paths::resolver::charge_dir_stream(self.blksize, budget)?;
            }
            Ok(entries)
        }
    }

    let worst_prot = build_protected_set(
        HOME,
        b"/",
        vec![],
        vec![],
        FoldRules::REV4,
        &fake,
        &mut FsCaps::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        &mut ComputeBudget::new(u64::MAX, usize::MAX),
    )
    .unwrap();
    // Warm thread-local `SharedSensitive` cache before comparing totals across
    // `st_blksize` values so every iteration charges identically.
    let _ = SharedSensitive::for_protected(&worst_prot);
    let walk_target = resolve_literal(
        b"/walk",
        b"/",
        HOME,
        TargetOrigin::SubjectPath { path_index: 0 },
        AccessMode::Read,
        &fake,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();

    #[cfg(target_os = "linux")]
    let worst_blksizes: &[i64] = &[4_096];
    #[cfg(all(unix, not(target_os = "linux")))]
    let worst_blksizes: &[i64] = &[4_096, 131_072, 1_048_576];

    let mut baseline_spent: Option<usize> = None;
    for &blksize in worst_blksizes {
        let worst = WorstCaseResolver {
            fake: &fake,
            real_empty: &real_empty_bytes,
            blksize,
        };
        let mut shared_caps = FsCaps::with_default_limits();
        let mut shared_budget = ComputeBudget::with_default_limits();
        let subj = resolve_subject_paths(
            &op_names,
            None,
            false,
            AccessMode::Read,
            &worst_prot,
            &worst,
            &mut shared_caps,
            &mut shared_budget,
        )
        .expect("4,096 operands must fit default limits");
        assert_eq!(subj.targets.len(), n_ops);
        assert!(all_clear(&subj.outcomes));
        assert!(!shared_budget.is_exhausted());

        let rec = check_recursive_root(
            &walk_target,
            LinkPolicy::default(),
            &[],
            &worst_prot,
            &worst,
            &mut shared_caps,
            &mut shared_budget,
        )
        .unwrap_or_else(|e| {
            panic!(
                "blksize {blksize}: 1,024 DirOpens after 4,096 operands must hit DirOpens cap, not Exhausted: {e:?}"
            )
        });
        assert!(
            has_unread(&rec.outcomes, |r| matches!(
                r,
                UnreadReason::WalkCapReached(FsCap::DirOpens)
            )),
            "blksize {blksize}: expected Unread(DirOpens), got {:?}",
            rec.outcomes
        );
        assert!(
            !rec.outcomes
                .iter()
                .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_))),
            "blksize {blksize}: must never turn into Exhausted: {:?}",
            rec.outcomes
        );
        assert!(!shared_budget.is_exhausted());

        let spent = limits::COMPUTE_BUDGET_ALLOC_BYTES - shared_budget.remaining_alloc_bytes();
        match baseline_spent {
            None => baseline_spent = Some(spent),
            Some(first) => assert_eq!(
                spent, first,
                "blksize {blksize}: permanent allocation total must not grow with st_blksize"
            ),
        }
    }

    // 2b. Single compound command (`cat f0000..f4094; rg pat /walk`): 4,095
    //     plain operands + 1 recursive root (= 4,096 Canonicalizations + 1,024
    //     DirOpens) at max valid `st_blksize` (1 MiB) inside one
    //     `resolve_command_targets` call ends at `Unread(DirOpens)`, never
    //     `Exhausted`.
    let mut cat_argv = Vec::with_capacity(n_ops);
    cat_argv.push(unquoted(b"cat"));
    for name in &op_names[..n_ops - 1] {
        cat_argv.push(unquoted(name.as_bytes()));
    }
    let u_cat = unit(0, cat_argv, vec![], Separator::Start, None);
    let eff_cat = reader_effects("cat", n_ops);
    let u_rg = unit(
        1,
        vec![unquoted(b"rg"), unquoted(b"pat"), unquoted(b"/walk")],
        vec![],
        Separator::Semi,
        None,
    );
    let eff_rg = ToolEffects {
        tool_name: Some("rg"),
        subcommand: None,
        roles: vec![
            OperandRole::Command,
            OperandRole::Pattern,
            OperandRole::Path,
        ],
        operand_access: vec![AccessMode::Read; 3],
        writes: false,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: true,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: vec![],
        home_readonly_eligible: true,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: vec![],
    };
    let worst_1m = WorstCaseResolver {
        fake: &fake,
        real_empty: &real_empty_bytes,
        blksize: 1_048_576,
    };
    let mut cmd_caps = FsCaps::with_default_limits();
    let mut cmd_budget = ComputeBudget::with_default_limits();
    let cmd_res = resolve_command_targets(
        &[u_cat, u_rg],
        &[eff_cat, eff_rg],
        b"/",
        &worst_prot,
        &worst_1m,
        &mut cmd_caps,
        &mut cmd_budget,
    )
    .expect("compound 4,095 operands + recursive walk at 1 MiB blksize must not exhaust");
    assert!(
        has_unread(&cmd_res.outcomes, |r| matches!(
            r,
            UnreadReason::WalkCapReached(FsCap::DirOpens)
        )),
        "expected Unread(DirOpens), got tail {:?}",
        &cmd_res.outcomes[cmd_res.outcomes.len().saturating_sub(5)..]
    );
    assert!(
        !cmd_res
            .outcomes
            .iter()
            .any(|r| matches!(r.outcome, PartOutcome::Exhausted(_))),
        "compound worst case must never turn into Exhausted"
    );
    assert!(!cmd_budget.is_exhausted());
}

#[cfg(unix)]
#[test]
fn round15_read_dir_peak_checks_precede_next_and_prevent_fd_leaks() {
    use std::os::unix::ffi::OsStrExt;

    use crate::policy::v4::paths::resolver::read_dir_unix_with_hooks;

    // Review 12, finding 2 & test gaps:
    // - both the allocation peak check and the compute peak check run BEFORE
    //   `dir.next()` (`on_iter` runs 0 times);
    // - the open fd count for `dir` returns to 0 after stream-charge
    //   Exhausted, after peak-check Exhausted, and after negative / absurd
    //   `st_blksize`;
    // - total compute deducted for a 255-byte name is not double-charged.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let dir = root.join("peak_and_fd_dir");
    std::fs::create_dir(&dir).unwrap();
    let long_name = "a".repeat(255);
    std::fs::write(dir.join(&long_name), b"x").unwrap();

    let dir_bytes = dir.as_os_str().as_bytes();
    let path_conv = if dir_bytes.len() >= 256 {
        dir_bytes.len() + 1
    } else {
        0
    };
    let path_units = dir_bytes.len().max(1) as u64;
    assert_eq!(count_open_fds_for_dir(&dir), 0);

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::fs::MetadataExt;

        use crate::policy::v4::paths::resolver::{
            NAME_ALLOC_PEAK, NAME_COMPUTE_PEAK, dir_stream_peak_for_blksize,
            read_dir_unix_with_blksize_override,
        };

        let blk = usize::try_from(std::fs::metadata(&dir).expect("stat dir").blksize())
            .expect("non-negative blksize");
        let stream_peak = dir_stream_peak_for_blksize(blk);

        // 1. Stream-charge Exhausted BEFORE `Dir::new` (both local blksize and
        //    injected 128 KiB): `after_open` observes 1 open fd, `on_iter` runs
        //    0 times, and fd count returns to 0 immediately.
        let mut opened = 0usize;
        let mut iters = 0usize;
        let mut b_stream = ComputeBudget::new(1_000_000, path_conv + stream_peak - 1);
        assert_eq!(
            read_dir_unix_with_hooks(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut b_stream,
                || {
                    opened += 1;
                    assert_eq!(count_open_fds_for_dir(&dir), 1);
                },
                || iters += 1,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        assert_eq!(opened, 1);
        assert_eq!(iters, 0);
        assert_eq!(count_open_fds_for_dir(&dir), 0);

        let mut opened_128k = 0usize;
        let mut iters_128k = 0usize;
        let mut b_128k = ComputeBudget::new(1_000_000, path_conv + 131_328 - 1);
        assert_eq!(
            read_dir_unix_with_blksize_override(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut b_128k,
                131_072,
                || {
                    opened_128k += 1;
                    assert_eq!(count_open_fds_for_dir(&dir), 1);
                },
                || iters_128k += 1,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        assert_eq!(opened_128k, 1);
        assert_eq!(iters_128k, 0);
        assert_eq!(count_open_fds_for_dir(&dir), 0);

        // 2. Per-entry allocation peak (`stream_extra + NAME_ALLOC_PEAK`)
        //    Exhausted BEFORE the first `dir.next()`: `Dir::new` succeeds,
        //    `on_iter` runs 0 times, and fd count returns to 0.
        for alloc_below_iter_peak in [
            path_conv + stream_peak,
            path_conv + stream_peak + NAME_ALLOC_PEAK - 1,
        ] {
            let mut opened = 0usize;
            let mut iters = 0usize;
            let mut b = ComputeBudget::new(1_000_000, alloc_below_iter_peak);
            assert_eq!(
                read_dir_unix_with_hooks(
                    dir_bytes,
                    &mut FsCaps::with_default_limits(),
                    &mut b,
                    || opened += 1,
                    || iters += 1,
                ),
                Err(ResolveError::Exhausted(Exhausted {
                    reason: ExhaustReason::AllocationBudget
                }))
            );
            assert_eq!(opened, 1);
            assert_eq!(
                iters, 0,
                "alloc budget {alloc_below_iter_peak} must fail before first dir.next()"
            );
            assert_eq!(count_open_fds_for_dir(&dir), 0);
        }

        // 3. Per-entry compute peak (`NAME_COMPUTE_PEAK`) Exhausted BEFORE the
        //    first `dir.next()` (review 12 finding 2: 1 unit left before
        //    `dir.next()`, plus exact boundary `NAME_COMPUTE_PEAK - 1`):
        //    `on_iter` runs 0 times and fd count returns to 0.
        for units_below_peak in [path_units + 2, path_units + 2 + NAME_COMPUTE_PEAK - 1] {
            let mut opened = 0usize;
            let mut iters = 0usize;
            let mut b = ComputeBudget::new(units_below_peak, 1_000_000);
            assert_eq!(
                read_dir_unix_with_hooks(
                    dir_bytes,
                    &mut FsCaps::with_default_limits(),
                    &mut b,
                    || opened += 1,
                    || iters += 1,
                ),
                Err(ResolveError::Exhausted(Exhausted {
                    reason: ExhaustReason::ComputeBudget
                }))
            );
            assert_eq!(opened, 1);
            assert_eq!(
                iters, 0,
                "compute budget {units_below_peak} must fail before first dir.next()"
            );
            assert_eq!(count_open_fds_for_dir(&dir), 0);
        }

        // 4. Negative and absurd `st_blksize`: `after_open` observes 1 open
        //    fd, `charge_dir_stream` returns `Io(Other)` before `Dir::new`,
        //    `on_iter` runs 0 times, budget stays unexhausted, and fd count
        //    returns to 0.
        for bad_blk in [-1i64, -4_096, 1_048_577, i64::MAX] {
            let mut opened = 0usize;
            let mut iters = 0usize;
            let mut b = ComputeBudget::with_default_limits();
            assert_eq!(
                read_dir_unix_with_blksize_override(
                    dir_bytes,
                    &mut FsCaps::with_default_limits(),
                    &mut b,
                    bad_blk,
                    || {
                        opened += 1;
                        assert_eq!(count_open_fds_for_dir(&dir), 1);
                    },
                    || iters += 1,
                ),
                Err(ResolveError::Io(FsIoError::Other)),
                "blksize {bad_blk} must fail with Io(Other)"
            );
            assert_eq!(opened, 1);
            assert_eq!(iters, 0);
            assert!(!b.is_exhausted());
            assert_eq!(count_open_fds_for_dir(&dir), 0);
        }

        // 5. Compute deduction parity: the 255-byte name charges `254` units
        //    once (never double-charged in `push_unix_dir_entry`), and the
        //    exact minimum compute budget is `deducted + NAME_COMPUTE_PEAK`.
        let start_units = 1_000_000u64;
        let mut gen_units = ComputeBudget::new(start_units, 1_000_000);
        let mut iter_count = 0usize;
        let entries = read_dir_unix_with_hooks(
            dir_bytes,
            &mut FsCaps::with_default_limits(),
            &mut gen_units,
            || {},
            || iter_count += 1,
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, long_name.as_bytes());
        let deducted = start_units - gen_units.remaining_units();
        assert_eq!(
            deducted,
            path_units + 1 + (iter_count as u64) + 254,
            "name compute must be charged once (not double-charged)"
        );

        let mut compute_short = ComputeBudget::new(deducted + NAME_COMPUTE_PEAK - 1, 1_000_000);
        assert_eq!(
            read_dir_unix_with_hooks(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut compute_short,
                || {},
                || {},
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::ComputeBudget
            }))
        );
        let mut compute_exact = ComputeBudget::new(deducted + NAME_COMPUTE_PEAK, 1_000_000);
        assert_eq!(
            read_dir_unix_with_hooks(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut compute_exact,
                || {},
                || {},
            )
            .unwrap()
            .len(),
            1
        );
        assert_eq!(compute_exact.remaining_units(), NAME_COMPUTE_PEAK);
        assert_eq!(count_open_fds_for_dir(&dir), 0);
    }

    #[cfg(target_os = "linux")]
    {
        use crate::policy::v4::paths::resolver::DIR_STREAM_ALLOC;

        // 1. Stream-charge Exhausted BEFORE `RawDir::new`: `after_open` sees 1
        //    open fd, `on_iter` runs 0 times, fd count returns to 0.
        let mut opened = 0usize;
        let mut iters = 0usize;
        let mut b_stream = ComputeBudget::new(1_000_000, path_conv + DIR_STREAM_ALLOC - 1);
        assert_eq!(
            read_dir_unix_with_hooks(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut b_stream,
                || {
                    opened += 1;
                    assert_eq!(count_open_fds_for_dir(&dir), 1);
                },
                || iters += 1,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        assert_eq!(opened, 1);
        assert_eq!(iters, 0);
        assert_eq!(count_open_fds_for_dir(&dir), 0);

        // 2. Compute Exhausted before first `raw_dir.next()`: `on_iter` runs 0
        //    times, fd count returns to 0.
        let mut opened_c = 0usize;
        let mut iters_c = 0usize;
        let mut b_comp = ComputeBudget::new(path_units, 1_000_000);
        assert_eq!(
            read_dir_unix_with_hooks(
                dir_bytes,
                &mut FsCaps::with_default_limits(),
                &mut b_comp,
                || opened_c += 1,
                || iters_c += 1,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::ComputeBudget
            }))
        );
        assert_eq!(opened_c, 1);
        assert_eq!(iters_c, 0);
        assert_eq!(count_open_fds_for_dir(&dir), 0);

        // 3. Compute deduction matches formula on Linux (no fstat +1).
        let start_units = 1_000_000u64;
        let mut gen_units = ComputeBudget::new(start_units, 1_000_000);
        let mut iter_count = 0usize;
        let entries = read_dir_unix_with_hooks(
            dir_bytes,
            &mut FsCaps::with_default_limits(),
            &mut gen_units,
            || {},
            || iter_count += 1,
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, long_name.as_bytes());
        assert_eq!(
            start_units - gen_units.remaining_units(),
            path_units + (iter_count as u64) + 254
        );
        assert_eq!(count_open_fds_for_dir(&dir), 0);
    }
}

#[cfg(unix)]
#[test]
fn round15_dt_unknown_push_unix_dir_entry_types_enoent_heap_and_charge_order() {
    use std::os::unix::fs::{FileTypeExt, symlink};
    use std::process::Command;

    use crate::policy::model::{DirEntry, FileType};
    use crate::policy::v4::paths::resolver::{DirStatBase, push_unix_dir_entry};

    // Review 12 (`DT_UNKNOWN` test gap): exercise `push_unix_dir_entry` with
    // `rustix::fs::FileType::Unknown` over a real tempdir covering:
    // - regular file, directory, symlink (valid and dangling -> SYMLINK_NOFOLLOW),
    //   and FIFO (`FileType::Other`);
    // - `ENOENT` (vanished entry) maps to `Io(Other)` (Unread), never
    //   `ResolveError::NotFound` (which would discard the whole listing);
    // - stat cap and compute are charged BEFORE `fstatat`;
    // - on non-Linux Unix: trailing-slash `dir_path` (`sep == 0`) and the
    //   `dir + name >= PATH_MAX` heap branch (charging `alloc_len` before
    //   allocating and before `statat`).
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonicalize tempdir");
    let dir = root.join("dt_unknown_dir");
    std::fs::create_dir(&dir).unwrap();

    let reg_path = dir.join("reg_file");
    let sub_path = dir.join("sub_dir");
    let link_path = dir.join("link_to_file");
    let dangling_path = dir.join("dangling_link");
    let fifo_path = dir.join("named_pipe");

    std::fs::write(&reg_path, b"hello").unwrap();
    std::fs::create_dir(&sub_path).unwrap();
    symlink(&reg_path, &link_path).unwrap();
    symlink(dir.join("nonexistent_target"), &dangling_path).unwrap();
    let mkfifo_status = Command::new("mkfifo")
        .arg(&fifo_path)
        .status()
        .expect("invoke mkfifo");
    assert!(mkfifo_status.success(), "mkfifo failed: {mkfifo_status:?}");
    assert!(
        std::fs::symlink_metadata(&fifo_path)
            .expect("stat fifo")
            .file_type()
            .is_fifo()
    );

    #[cfg(target_os = "linux")]
    let dir_fd = {
        use rustix::fs::{Mode, OFlags, open};
        open(
            &dir,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .expect("open tempdir")
    };
    #[cfg(not(target_os = "linux"))]
    let dir_bytes = {
        use std::os::unix::ffi::OsStrExt;
        dir.as_os_str().as_bytes()
    };

    let make_base = || -> DirStatBase<'_> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsFd;
            DirStatBase::Fd(dir_fd.as_fd())
        }
        #[cfg(not(target_os = "linux"))]
        {
            DirStatBase::Path(dir_bytes)
        }
    };

    // 1. `.` and `..` are skipped even under `DT_UNKNOWN` with zero stats left.
    let mut out = Vec::new();
    for dot in [c".", c".."] {
        push_unix_dir_entry(
            make_base(),
            dot,
            rustix::fs::FileType::Unknown,
            &mut out,
            &mut FsCaps::new(100, 100, 0, 100, 100),
            &mut ComputeBudget::with_default_limits(),
            false,
            0,
        )
        .unwrap();
    }
    assert!(out.is_empty());

    // 2. Real file, dir, symlink, dangling symlink, and FIFO classified via
    //    `DT_UNKNOWN`, charging exactly 1 stat per entry.
    let mut type_caps = FsCaps::new(100, 100, 5, 100, 100);
    let mut type_budget = ComputeBudget::with_default_limits();
    let cases: [(&std::ffi::CStr, FileType); 5] = [
        (c"reg_file", FileType::File),
        (c"sub_dir", FileType::Dir),
        (c"link_to_file", FileType::Symlink),
        (c"dangling_link", FileType::Symlink),
        (c"named_pipe", FileType::Other),
    ];
    for (name, _) in cases {
        push_unix_dir_entry(
            make_base(),
            name,
            rustix::fs::FileType::Unknown,
            &mut out,
            &mut type_caps,
            &mut type_budget,
            false,
            0,
        )
        .unwrap_or_else(|e| panic!("DT_UNKNOWN failed for {name:?}: {e:?}"));
    }
    assert_eq!(
        out,
        cases
            .iter()
            .map(|(n, ft)| DirEntry {
                name: n.to_bytes().to_vec(),
                file_type: *ft,
            })
            .collect::<Vec<_>>()
    );
    // All 5 stats were consumed; a 6th `DT_UNKNOWN` entry now trips `Stats`.
    assert_eq!(
        push_unix_dir_entry(
            make_base(),
            c"reg_file",
            rustix::fs::FileType::Unknown,
            &mut out,
            &mut type_caps,
            &mut type_budget,
            false,
            0,
        ),
        Err(ResolveError::CapReached(CapReached { cap: FsCap::Stats }))
    );

    // 3. `ENOENT` (entry removed between listing and stat) maps to `Io(Other)`
    //    (Unread), NEVER `ResolveError::NotFound` (so callers do not discard
    //    the whole listing as absent), and leaves `out` intact.
    let before_len = out.len();
    assert_eq!(
        push_unix_dir_entry(
            make_base(),
            c"vanished_entry",
            rustix::fs::FileType::Unknown,
            &mut out,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
            false,
            0,
        ),
        Err(ResolveError::Io(FsIoError::Other))
    );
    assert_eq!(out.len(), before_len);

    // 4. Stat cap and compute are charged BEFORE the syscall (checked on BOTH
    //    existing `reg_file` and missing `vanished_entry`: if `statat` ran
    //    first, `vanished_entry` would return `Io(Other)` instead of
    //    `CapReached(Stats)` or `Exhausted(ComputeBudget)`).
    for probe in [c"reg_file", c"vanished_entry"] {
        let name_len = probe.to_bytes().len();
        let name_charge = name_len.saturating_sub(1) as u64;
        #[cfg(target_os = "linux")]
        let aux_charge = name_len.max(1) as u64;
        #[cfg(not(target_os = "linux"))]
        let aux_charge = (dir_bytes.len() + 1 + name_len).max(1) as u64;

        let mut scratch = Vec::new();
        assert_eq!(
            push_unix_dir_entry(
                make_base(),
                probe,
                rustix::fs::FileType::Unknown,
                &mut scratch,
                &mut FsCaps::new(100, 100, 0, 100, 100),
                &mut ComputeBudget::with_default_limits(),
                false,
                0,
            ),
            Err(ResolveError::CapReached(CapReached { cap: FsCap::Stats })),
            "stat cap must precede fstatat for {probe:?}"
        );
        assert_eq!(
            push_unix_dir_entry(
                make_base(),
                probe,
                rustix::fs::FileType::Unknown,
                &mut scratch,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::new(name_charge + aux_charge - 1, 1_000_000),
                false,
                0,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::ComputeBudget
            })),
            "aux stat compute must precede fstatat for {probe:?}"
        );
        // With `name_compute_precharged = true`, only `aux_charge` is needed
        // before the syscall.
        assert_eq!(
            push_unix_dir_entry(
                make_base(),
                probe,
                rustix::fs::FileType::Unknown,
                &mut scratch,
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::new(aux_charge - 1, 1_000_000),
                true,
                0,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::ComputeBudget
            }))
        );
    }
    // Exactly `aux_charge` units on `vanished_entry` (with precharged name)
    // reaches `statat` and returns `Io(Other)`.
    #[cfg(target_os = "linux")]
    let vanished_aux = c"vanished_entry".to_bytes().len() as u64;
    #[cfg(not(target_os = "linux"))]
    let vanished_aux = (dir_bytes.len() + 1 + c"vanished_entry".to_bytes().len()) as u64;
    assert_eq!(
        push_unix_dir_entry(
            make_base(),
            c"vanished_entry",
            rustix::fs::FileType::Unknown,
            &mut Vec::new(),
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::new(vanished_aux, 1_000_000),
            true,
            0,
        ),
        Err(ResolveError::Io(FsIoError::Other))
    );

    // 5. Non-Linux Unix `stat_dir_child_by_path`: trailing slash (`sep == 0`)
    //    and the `dir + name >= PATH_MAX` heap branch (charging `stats`,
    //    compute, and `alloc_len` + headroom before `statat`).
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use crate::policy::v4::paths::resolver::PATH_MAX;

        let mut slash_dir = dir_bytes.to_vec();
        slash_dir.push(b'/');
        let mut slash_out = Vec::new();
        push_unix_dir_entry(
            DirStatBase::Path(&slash_dir),
            c"reg_file",
            rustix::fs::FileType::Unknown,
            &mut slash_out,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
            false,
            0,
        )
        .unwrap();
        assert_eq!(slash_out.len(), 1);
        assert_eq!(slash_out[0].file_type, FileType::File);

        let mut long_dir = dir_bytes.to_vec();
        while long_dir.len() + 1 + b"reg_file".len() < PATH_MAX {
            long_dir.extend_from_slice(b"/.");
        }
        let full_len = long_dir.len() + 1 + b"reg_file".len();
        assert!(full_len >= PATH_MAX);
        let alloc_len = full_len + 1;

        // Stat cap = 0 precedes compute, heap alloc, and syscall.
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::new(100, 100, 0, 100, 100),
                &mut ComputeBudget::with_default_limits(),
                true,
                0,
            ),
            Err(ResolveError::CapReached(CapReached { cap: FsCap::Stats }))
        );
        // Compute (`full_len`) precedes heap alloc and syscall.
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::new((full_len - 1) as u64, 1_000_000),
                true,
                0,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::ComputeBudget
            }))
        );
        // Heap allocation (`alloc_len`) precedes `Vec::with_capacity` and `statat`.
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::new(1_000_000, alloc_len - 1),
                true,
                0,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        // At exact `alloc_len`, enters the heap branch, deducts `alloc_len`
        // (leaving 0), and reaches `statat` (`ENAMETOOLONG` -> `Io(Other)`).
        let mut exact_heap = ComputeBudget::new(1_000_000, alloc_len);
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::with_default_limits(),
                &mut exact_heap,
                true,
                0,
            ),
            Err(ResolveError::Io(FsIoError::Other))
        );
        assert_eq!(exact_heap.remaining_alloc_bytes(), 0);

        // Live-stream headroom is also enforced on the heap branch.
        let headroom = 500usize;
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::with_default_limits(),
                &mut ComputeBudget::new(1_000_000, alloc_len + headroom - 1),
                true,
                headroom,
            ),
            Err(ResolveError::Exhausted(Exhausted {
                reason: ExhaustReason::AllocationBudget
            }))
        );
        let mut with_headroom = ComputeBudget::new(1_000_000, alloc_len + headroom);
        assert_eq!(
            push_unix_dir_entry(
                DirStatBase::Path(&long_dir),
                c"reg_file",
                rustix::fs::FileType::Unknown,
                &mut Vec::new(),
                &mut FsCaps::with_default_limits(),
                &mut with_headroom,
                true,
                headroom,
            ),
            Err(ResolveError::Io(FsIoError::Other))
        );
        assert_eq!(with_headroom.remaining_alloc_bytes(), headroom);
    }
}

#[test]
fn round15_attach_applicable_gap_edge_cases() {
    use crate::policy::v4::paths::sensitive::{check_target_into, push_target_records};

    // Review 12 (`attach_applicable_gap` test gaps):
    // 1. A variant-only glob match with BOTH an `AnyTarget` gap and an
    //    incomplete alias table gets NEITHER reason.
    // 2. A target with an `UnlistedNameEquivalence` Unread plus a gap keeps
    //    BOTH reasons.
    // 3. A write-only gap on a `Read` target is not attached (and IS attached
    //    on `Write` / `ReadWrite`).
    // 4. Exhaustion inside `push_alias_records` loses only the gap Unread and
    //    keeps the call `Exhausted`.
    let join_home = |parts: &[&[u8]]| -> Vec<u8> {
        let mut out = HOME.to_vec();
        for p in parts {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        out
    };
    let ssh_key = join_home(&[b".ssh", b"id_rsa"]);
    // Use folded spelling `.AWS/credentials` so the `AnyTarget` gap `R1` comes
    // exclusively from `ProtectedSet::identity_gaps` (`attach_applicable_gap`)
    // while `RootAliases` (which probes lowercase `.aws/credentials`) stays
    // completely independent.
    let aws_cred_upper = join_home(&[b".AWS", b"credentials"]);
    let azure_dir = join_home(&[b".azure"]);
    let pypirc = join_home(&[b".pypirc"]);
    let proj_readme = join_home(&[b"proj", b"readme"]);
    let r1 = UnreadReason::UnresolvablePath {
        path: aws_cred_upper.clone(),
    };
    let r2 = UnreadReason::UnresolvablePath {
        path: azure_dir.clone(),
    };

    // 1. Variant-only glob match with both an `AnyTarget` gap (`R1`) and an
    //    incomplete alias table (`R2`): gets neither `R1` nor `R2`.
    let mut fs1 = FakeFs::new();
    fs1.add_file(&ssh_key);
    fs1.add_file(&aws_cred_upper);
    fs1.set_stat_error(&aws_cred_upper, FsIoError::PermissionDenied);
    fs1.mkdir_all(&azure_dir);
    fs1.add_symlink(b"/h/u/proj/key", &ssh_key);
    fs1.add_file(b"/h/u/proj/.hidden");
    let prot1 = default_build(&fs1);
    assert_eq!(
        prot1.identity_gaps,
        vec![IdentityGap {
            reason: r1.clone(),
            scope: GapScope::AnyTarget,
            write_only: false,
        }]
    );
    fs1.set_dir_read_error(&azure_dir, FsIoError::PermissionDenied);

    let part_op = PartId::Operand {
        unit: UnitIndex(0),
        argv_index: 1,
    };
    let exp = expand_shell_glob(
        &unquoted(b"proj/*"),
        HOME,
        HOME,
        part_op.clone(),
        AccessMode::Read,
        &fs1,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert_eq!(exp.variant_only_matches.len(), 1);
    let mut direct_vo_out = Vec::new();
    push_target_records(
        &exp.variant_only_matches[0],
        &prot1,
        &fs1,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
        &mut RootAliases::default(),
        &mut direct_vo_out,
        true,
    )
    .unwrap();
    assert_eq!(
        direct_vo_out,
        vec![PartResult {
            part: part_op,
            outcome: PartOutcome::Unread(UnreadReason::VariantOnlyGlobMatch {
                pattern: b"/h/u/proj/.hidden".to_vec(),
            }),
        }],
        "variant-only target must get neither AnyTarget gap nor incomplete alias reason"
    );

    // End-to-end command `cat proj/*`: `proj/key` hits HardDeny (suppressing
    // `R1` & `R2`) and `proj/.hidden` is variant-only (suppressing `R1` & `R2`),
    // so neither `R1` nor `R2` appears anywhere in the call's outcomes.
    let cmd_vo = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b"proj/*")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot1,
        &fs1,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .unwrap();
    assert!(has_hard_deny(&cmd_vo.outcomes, "credential-read"));
    assert!(has_unread(&cmd_vo.outcomes, |r| matches!(
        r,
        UnreadReason::VariantOnlyGlobMatch { .. }
    )));
    assert!(
        !has_unread(&cmd_vo.outcomes, |r| r == &r1),
        "must not attach AnyTarget gap R1: {:?}",
        cmd_vo.outcomes
    );
    assert!(
        !has_unread(&cmd_vo.outcomes, |r| r == &r2),
        "must not attach incomplete alias R2: {:?}",
        cmd_vo.outcomes
    );

    // 2. Target with `UnlistedNameEquivalence` Unread PLUS an `AnyTarget` gap
    //    (`R1`) keeps BOTH reasons (with `RootAliases::incomplete == None`,
    //    proving `R1` comes strictly from `attach_applicable_gap`; and when
    //    the alias table is also incomplete with `R2`, keeps all three).
    let nfc_cafe = b"/h/u/caf\xc3\xa9".to_vec();
    let nfd_cafe = b"/h/u/cafe\xcc\x81".to_vec();
    let mut fs2 = FakeFs::new();
    fs2.add_file(&nfc_cafe);
    fs2.add_file(&nfd_cafe);
    fs2.add_file(&aws_cred_upper);
    fs2.set_stat_error(&aws_cred_upper, FsIoError::PermissionDenied);
    fs2.mkdir_all(&azure_dir);
    let prot2 = build_with(&fs2, &[&nfc_cafe], &[]);
    assert_eq!(
        prot2.identity_gaps,
        vec![IdentityGap {
            reason: r1.clone(),
            scope: GapScope::AnyTarget,
            write_only: false,
        }]
    );
    let mut check_aliases = RootAliases::default();
    let pre_scan = check_aliases
        .scan(
            &nfd_cafe,
            &prot2,
            &fs2,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
    assert_eq!(
        pre_scan.unread, None,
        "RootAliases must be complete so R1 comes strictly from attach_applicable_gap"
    );

    let eq_subj = subject("cafe\u{0301}", AccessMode::Read, &prot2, &fs2);
    assert!(!has_any_hard_deny(&eq_subj.outcomes));
    assert!(
        has_unread(&eq_subj.outcomes, |r| matches!(
            r,
            UnreadReason::UnlistedNameEquivalence { path } if path == &nfd_cafe
        )),
        "must retain UnlistedNameEquivalence: {:?}",
        eq_subj.outcomes
    );
    assert!(
        has_unread(&eq_subj.outcomes, |r| r == &r1),
        "must ALSO retain AnyTarget gap R1 alongside UnlistedNameEquivalence: {:?}",
        eq_subj.outcomes
    );

    // With an incomplete alias table (`R2`) as well, all three distinct Unread
    // reasons are retained.
    fs2.set_dir_read_error(&azure_dir, FsIoError::PermissionDenied);
    let eq_all3 = subject("cafe\u{0301}", AccessMode::Read, &prot2, &fs2);
    assert!(has_unread(&eq_all3.outcomes, |r| matches!(
        r,
        UnreadReason::UnlistedNameEquivalence { path } if path == &nfd_cafe
    )));
    assert!(has_unread(&eq_all3.outcomes, |r| r == &r1));
    assert!(has_unread(&eq_all3.outcomes, |r| r == &r2));

    // 3. Write-only gap on a `Read` target is NOT attached (and IS attached on
    //    `Write` and `ReadWrite`). Using a folded spelling `/h/u/ATRIUM_CFG`
    //    with `stat_error` produces a `write_only: true` `AnyTarget` gap in
    //    `ProtectedSet` while leaving `RootAliases` complete.
    let wo_cfg = join_home(&[b"atrium_cfg"]);
    let wo_cfg_upper = join_home(&[b"ATRIUM_CFG"]);
    let wo_reason = UnreadReason::UnresolvablePath {
        path: wo_cfg_upper.clone(),
    };
    let mut fs3 = FakeFs::new();
    fs3.add_file(&wo_cfg_upper);
    fs3.set_stat_error(&wo_cfg_upper, FsIoError::PermissionDenied);
    fs3.add_file(&proj_readme);
    let prot3 = build_with(&fs3, &[], &[&wo_cfg]);
    assert_eq!(
        prot3.identity_gaps,
        vec![IdentityGap {
            reason: wo_reason.clone(),
            scope: GapScope::AnyTarget,
            write_only: true,
        }]
    );

    let wo_read = subject("proj/readme", AccessMode::Read, &prot3, &fs3);
    assert!(
        all_clear(&wo_read.outcomes),
        "write-only gap must not attach to Read target: {:?}",
        wo_read.outcomes
    );
    for write_access in [AccessMode::Write, AccessMode::ReadWrite] {
        let wo_write = subject("proj/readme", write_access, &prot3, &fs3);
        assert!(
            has_unread(&wo_write.outcomes, |r| r == &wo_reason),
            "write-only gap must attach to {write_access:?} target: {:?}",
            wo_write.outcomes
        );
    }

    // 4. Exhaustion inside `push_alias_records` loses only the gap Unread and
    //    keeps the call `Exhausted` (preserving any earlier StoreHit).
    let mut fs4 = FakeFs::new();
    fs4.add_file(&aws_cred_upper);
    fs4.set_stat_error(&aws_cred_upper, FsIoError::PermissionDenied);
    fs4.add_file(&pypirc);
    fs4.add_file(&proj_readme);
    let prot4 = default_build(&fs4);
    assert_eq!(
        prot4.identity_gaps,
        vec![IdentityGap {
            reason: r1.clone(),
            scope: GapScope::AnyTarget,
            write_only: false,
        }]
    );

    // Warm `SharedSensitive` cache before measuring compute costs.
    let _ = subject(".pypirc", AccessMode::Read, &prot4, &fs4);

    // 4a. Direct `push_target_records` on `.pypirc`: exhausts 1 unit into
    //     `push_alias_records`, keeps StoreHit, drops only the gap Unread.
    let pypirc_target = literal(&pypirc, AccessMode::Read, &fs4);
    let mut b_check = ComputeBudget::with_default_limits();
    check_target_into(
        &pypirc_target,
        &prot4,
        &mut b_check,
        &mut Vec::new(),
        true,
        false,
    )
    .unwrap();
    let check_cost = limits::COMPUTE_BUDGET_UNITS - b_check.remaining_units();
    let mut direct_out = Vec::new();
    let mut direct_budget = ComputeBudget::new(check_cost + 1, limits::COMPUTE_BUDGET_ALLOC_BYTES);
    assert_eq!(
        push_target_records(
            &pypirc_target,
            &prot4,
            &fs4,
            &mut FsCaps::with_default_limits(),
            &mut direct_budget,
            &mut RootAliases::default(),
            &mut direct_out,
            true,
        ),
        Err(Exhausted {
            reason: ExhaustReason::ComputeBudget
        })
    );
    assert!(has_store_hit(&direct_out), "{direct_out:?}");
    assert!(!has_unread(&direct_out, |r| r == &r1), "{direct_out:?}");
    assert!(direct_budget.is_exhausted());

    // 4b. End-to-end `resolve_subject_paths` (on `.pypirc` and `proj/readme`)
    //     and `resolve_command_targets` (`cat .pypirc`): exhausting halfway
    //     through `push_alias_records` skips only `attach_applicable_gap` and
    //     keeps the call `Exhausted`.
    let mut b_alias = ComputeBudget::with_default_limits();
    RootAliases::default()
        .scan(
            &pypirc,
            &prot4,
            &fs4,
            &mut FsCaps::with_default_limits(),
            &mut b_alias,
        )
        .unwrap();
    let alias_cost = limits::COMPUTE_BUDGET_UNITS - b_alias.remaining_units();
    assert!(alias_cost > 500, "expected substantial alias scan cost");

    for raw in [".pypirc", "proj/readme"] {
        let mut b_full1 = ComputeBudget::with_default_limits();
        let _ = resolve_subject_paths(
            &[raw.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot4,
            &fs4,
            &mut FsCaps::with_default_limits(),
            &mut b_full1,
        )
        .unwrap();
        let full_cost = limits::COMPUTE_BUDGET_UNITS - b_full1.remaining_units();
        assert!(full_cost > alias_cost);

        let mut mid_budget = ComputeBudget::new(
            full_cost - alias_cost / 2,
            limits::COMPUTE_BUDGET_ALLOC_BYTES,
        );
        let res = resolve_subject_paths(
            &[raw.to_string()],
            None,
            false,
            AccessMode::Read,
            &prot4,
            &fs4,
            &mut FsCaps::with_default_limits(),
            &mut mid_budget,
        )
        .expect("partial outcome + Exhausted must be returned");
        assert!(
            res.outcomes.iter().any(|r| matches!(
                r.outcome,
                PartOutcome::Exhausted(ExhaustReason::ComputeBudget)
            )),
            "{raw}: call must stay Exhausted: {:?}",
            res.outcomes
        );
        assert!(
            !has_unread(&res.outcomes, |r| r == &r1),
            "{raw}: exhaustion inside push_alias_records loses only the gap Unread: {:?}",
            res.outcomes
        );
        if raw == ".pypirc" {
            assert!(has_store_hit(&res.outcomes), "{:?}", res.outcomes);
        } else {
            assert!(
                res.outcomes
                    .iter()
                    .any(|r| matches!(r.outcome, PartOutcome::Clear)),
                "{:?}",
                res.outcomes
            );
        }
        assert!(mid_budget.is_exhausted());
    }

    let mut b_cmd_full = ComputeBudget::with_default_limits();
    let _ = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b".pypirc")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot4,
        &fs4,
        &mut FsCaps::with_default_limits(),
        &mut b_cmd_full,
    )
    .unwrap();
    let cmd_full_cost = limits::COMPUTE_BUDGET_UNITS - b_cmd_full.remaining_units();
    let mut cmd_mid_budget = ComputeBudget::new(
        cmd_full_cost - alias_cost / 2,
        limits::COMPUTE_BUDGET_ALLOC_BYTES,
    );
    let cmd_res = resolve_command_targets(
        &[unit(
            0,
            vec![unquoted(b"cat"), unquoted(b".pypirc")],
            vec![],
            Separator::Start,
            None,
        )],
        &[reader_effects("cat", 2)],
        HOME,
        &prot4,
        &fs4,
        &mut FsCaps::with_default_limits(),
        &mut cmd_mid_budget,
    )
    .expect("command call with partial StoreHit must return Exhausted");
    assert!(has_store_hit(&cmd_res.outcomes), "{:?}", cmd_res.outcomes);
    assert!(
        cmd_res.outcomes.iter().any(|r| matches!(
            r.outcome,
            PartOutcome::Exhausted(ExhaustReason::ComputeBudget)
        )),
        "{:?}",
        cmd_res.outcomes
    );
    assert!(
        !has_unread(&cmd_res.outcomes, |r| r == &r1),
        "{:?}",
        cmd_res.outcomes
    );
    assert!(cmd_mid_budget.is_exhausted());
}

/// M1-52 B3 (§5, "`cd`"; D-201): a `cd` moves resolution only when the
/// model knows it runs and succeeds. One that may not run (after `||`, or
/// after `&&` behind a unit that isn't a followed `cd`) or may fail (its
/// folder can't be entered) leaves the later units' cwd unknown, so they are
/// `Unread(UnknownCwd)`. D-206 (M1-52 round 8, amends D-201): the shell may
/// still be in the last folder the model knew, so a relative operand is
/// also resolved there and a hard-deny hit there stands (`x` links to the
/// key at `/h/u`; `sub/y` at `/h/u/sub`). A chain of followed `cd`s still
/// moves it, and P2 records the cwd each unit ran in (M1-52 B2).
#[test]
fn m1_52_b3_cd_that_may_not_run_or_fail_makes_cwd_unknown() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/x", b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub/deep");
    fs.mkdir_all(b"/h/u/other");
    fs.add_symlink(b"/h/u/sub/y", b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/sub/deep/z", b"/h/u/.ssh/id_rsa");
    fs.set_dir_unreadable(b"/h/u/locked", FsIoError::PermissionDenied);
    let prot = default_protected(&fs);
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let run = |units: Vec<CommandUnit>, effs: Vec<ToolEffects>| {
        resolve_command_targets(
            &units,
            &effs,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths, i: usize| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(i))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };
    let cd = |i: usize, dir: &[u8], sep: Separator| {
        unit(i, vec![unquoted(b"cd"), unquoted(dir)], vec![], sep, None)
    };
    let cat = |i: usize, file: &[u8], sep: Separator| {
        unit(i, vec![unquoted(b"cat"), unquoted(file)], vec![], sep, None)
    };

    // `pwd || cd sub; cat x`: the `cd` may not run
    let res = run(
        vec![
            unit(0, vec![unquoted(b"pwd")], vec![], Separator::Start, None),
            cd(1, b"sub", Separator::Or),
            cat(2, b"x", Separator::Semi),
        ],
        vec![
            reader_effects("pwd", 1),
            cd_eff.clone(),
            reader_effects("cat", 2),
        ],
    );
    assert!(unknown_cwd(&res, 2), "{:?}", res.outcomes);
    // D-206: `x` at the last known cwd `/h/u` links to the key
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // `cat /missing && cd sub; cat x`: the `cd` runs only if `cat` worked
    let res = run(
        vec![
            cat(0, b"/missing", Separator::Start),
            cd(1, b"sub", Separator::And),
            cat(2, b"x", Separator::Semi),
        ],
        vec![
            reader_effects("cat", 2),
            cd_eff.clone(),
            reader_effects("cat", 2),
        ],
    );
    assert!(unknown_cwd(&res, 2), "{:?}", res.outcomes);
    // D-206: `x` at the last known cwd `/h/u`
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // `cd locked; cat x`: the folder can't be entered, so the `cd` fails
    let res = run(
        vec![
            cd(0, b"locked", Separator::Start),
            cat(1, b"x", Separator::Semi),
        ],
        vec![cd_eff.clone(), reader_effects("cat", 2)],
    );
    assert!(unknown_cwd(&res, 1), "{:?}", res.outcomes);
    // D-206: the shell stayed in `/h/u`, where `x` links to the key
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // `cd sub || cd other; cat y`: after a followed `cd`, a `||` `cd` is
    // read as unknown too (fail closed)
    let res = run(
        vec![
            cd(0, b"sub", Separator::Start),
            cd(1, b"other", Separator::Or),
            cat(2, b"y", Separator::Semi),
        ],
        vec![cd_eff.clone(), cd_eff.clone(), reader_effects("cat", 2)],
    );
    assert!(unknown_cwd(&res, 2), "{:?}", res.outcomes);
    // D-206: the last known cwd is `/h/u/sub` (the followed `cd`), where
    // `y` links to the key
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
    // the last known cwd is recorded for the unit resolved at an unknown cwd
    assert!(
        res.unit_last_known_cwds.contains(&(
            UnitIndex(2),
            b"/h/u/sub".to_vec(),
            b"/h/u/sub".to_vec()
        )),
        "{:?}",
        res.unit_last_known_cwds
    );

    // `pwd || cd sub; cat q`: nothing protected named `q` at the last known
    // cwd: Unread, no hit (D-206 changes nothing there)
    let res = run(
        vec![
            unit(0, vec![unquoted(b"pwd")], vec![], Separator::Start, None),
            cd(1, b"sub", Separator::Or),
            cat(2, b"q", Separator::Semi),
        ],
        vec![
            reader_effects("pwd", 1),
            cd_eff.clone(),
            reader_effects("cat", 2),
        ],
    );
    assert!(unknown_cwd(&res, 2), "{:?}", res.outcomes);
    assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);

    // `cd sub; cat y`: an ordinary `cd` moves resolution, as on `dev`
    let res = run(
        vec![
            cd(0, b"sub", Separator::Start),
            cat(1, b"y", Separator::Semi),
        ],
        vec![cd_eff.clone(), reader_effects("cat", 2)],
    );
    assert!(!unknown_cwd(&res, 1), "{:?}", res.outcomes);
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
    assert!(
        res.unit_cwds
            .contains(&(UnitIndex(1), b"/h/u/sub".to_vec(), b"/h/u/sub".to_vec())),
        "{:?}",
        res.unit_cwds
    );

    // `cd sub && cd deep && cat z`: each `cd` runs only if the one before
    // it worked, and the model followed that one
    let res = run(
        vec![
            cd(0, b"sub", Separator::Start),
            cd(1, b"deep", Separator::And),
            cat(2, b"z", Separator::And),
        ],
        vec![cd_eff.clone(), cd_eff, reader_effects("cat", 2)],
    );
    assert!(!unknown_cwd(&res, 2), "{:?}", res.outcomes);
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
}

/// M1-52 round 2 (§5, D-201, the `cd` allowlist): the model follows a `cd`
/// only with exactly one literal operand, so a bare `cd` (home) is never
/// followed: `cat x` after it has an unknown cwd whether home is a regular
/// file, missing, a folder without search permission (where the `cd`
/// fails), or an ordinary folder.
#[test]
fn m1_52_r2_bare_cd_is_not_followed() {
    let run = |fs: &FakeFs| {
        let prot = build_protected_set(
            b"/h/u",
            b"/w",
            vec![],
            vec![],
            FoldRules::REV4,
            fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("build_protected_set fits default budget");
        resolve_command_targets(
            &[
                unit(0, vec![unquoted(b"cd")], vec![], Separator::Start, None),
                unit(
                    1,
                    vec![unquoted(b"cat"), unquoted(b"x")],
                    vec![],
                    Separator::Semi,
                    None,
                ),
            ],
            &[reader_effects("cd", 1), reader_effects("cat", 2)],
            b"/w",
            &prot,
            fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(1))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };

    // home is a regular file
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/w");
    fs.add_file(b"/h/u");
    let res = run(&fs);
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);

    // home is missing
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/w");
    fs.mkdir_all(b"/h");
    let res = run(&fs);
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);

    // home can't be entered
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/w");
    fs.set_dir_unreadable(b"/h/u", FsIoError::PermissionDenied);
    let res = run(&fs);
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);

    // an ordinary home folder: still not followed
    let mut fs = FakeFs::new();
    fs.mkdir_all(b"/w");
    fs.mkdir_all(b"/h/u");
    let res = run(&fs);
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);
    assert!(
        !res.unit_cwds.iter().any(|(u, _, _)| *u == UnitIndex(1)),
        "{:?}",
        res.unit_cwds
    );
}

/// M1-52 round 2 (§5, D-201): the `cd` allowlist, unit by unit. `sub/y`
/// links to the key and there is no `/h/u/y`, so `cat y` after a followed
/// `cd sub` is a HardDeny hit, and after any other unit that may move the
/// cwd it is `UnknownCwd` with no hit (§1: an over-approximation never
/// claims a hit at the wrong cwd).
#[test]
fn m1_52_r2_cd_allowlist_follows_only_plain_cds() {
    use crate::policy::model::{RemovedWrapper, StdFd, WrapperKind};
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub");
    fs.add_symlink(b"/h/u/sub/y", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let words = |ws: &[&[u8]]| ws.iter().map(|w| unquoted(w)).collect::<Vec<_>>();
    let wrapper = |kind: WrapperKind, ws: &[&[u8]]| RemovedWrapper {
        kind,
        words: words(ws),
    };
    // `first; cat y`, with `first`'s argv, removed wrappers and redirects,
    // and whether P1 left part of the line Unread
    let run = |argv: &[&[u8]],
               wrappers: Vec<RemovedWrapper>,
               redirects: Vec<ModelRedirect>,
               p1_unread: bool| {
        let mut first = unit(0, words(argv), redirects, Separator::Start, None);
        first.removed_wrappers = wrappers;
        let name = if argv[0] == b"cd" { "cd" } else { "other" };
        resolve_command_targets_with_unread(
            &[
                first,
                unit(1, words(&[b"cat", b"y"]), vec![], Separator::Semi, None),
            ],
            &[reader_effects(name, argv.len()), reader_effects("cat", 2)],
            p1_unread,
            false,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(1))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };
    let followed = |res: &crate::policy::model::ResolvedCallPaths| {
        !unknown_cwd(res) && has_hard_deny(&res.outcomes, "credential-read")
    };
    let not_followed = |res: &crate::policy::model::ResolvedCallPaths| {
        unknown_cwd(res) && !has_any_hard_deny(&res.outcomes)
    };
    let dev_null = || unquoted(b"/dev/null");

    // followed: the plain builtin `cd` with one literal operand
    for argv in [
        &[b"cd".as_slice(), b"sub"][..],
        &[b"cd", b"-P", b"sub"],
        &[b"cd", b"-L", b"-P", b"--", b"sub"],
        &[b"cd", b"--", b"sub"],
    ] {
        let res = run(argv, vec![], vec![], false);
        assert!(followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    for ws in [&[b"command".as_slice()][..], &[b"command", b"--"]] {
        let res = run(
            &[b"cd", b"sub"],
            vec![wrapper(WrapperKind::Command, ws)],
            vec![],
            false,
        );
        assert!(followed(&res), "{ws:?} cd sub: {:?}", res.outcomes);
    }
    let res = run(
        &[b"cd", b"sub"],
        vec![],
        vec![
            ModelRedirect::Write { target: dev_null() },
            ModelRedirect::Dup {
                from: StdFd::Stderr,
                to: StdFd::Stdout,
            },
        ],
        false,
    );
    assert!(followed(&res), "cd sub >/dev/null 2>&1: {:?}", res.outcomes);

    // not followed: P1 left part of the line Unread (a subshell, `&`, a
    // function body, a substitution, anywhere in the line)
    let res = run(&[b"cd", b"sub"], vec![], vec![], true);
    assert!(not_followed(&res), "P1 Unread: {:?}", res.outcomes);

    // not followed: other commands that may move the cwd, and `cd` spelled
    // or invoked otherwise
    for argv in [
        &[b"pushd".as_slice(), b"sub"][..],
        &[b"popd"],
        &[b"chdir", b"sub"],
        &[b"PUSHD", b"sub"],
        &[b"eval", b"cd sub"],
        &[b"source", b"f"],
        &[b".", b"f"],
        &[b"builtin", b"cd", b"sub"],
        &[b"builtin", b"--", b"cd", b"sub"],
        &[b"builtin", b"chdir", b"sub"],
        &[b"builtin", b"command", b"cd", b"sub"],
        &[b"command", b"-p", b"cd", b"sub"],
        &[b"CD", b"sub"],
        &[b"/usr/bin/cd", b"sub"],
    ] {
        let res = run(argv, vec![], vec![], false);
        assert!(not_followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // not followed: a `cd` behind the shell's own `exec` or `time`
    for (kind, ws) in [
        (WrapperKind::Exec, &[b"exec".as_slice()][..]),
        (WrapperKind::Time, &[b"time"]),
    ] {
        let res = run(&[b"cd", b"sub"], vec![wrapper(kind, ws)], vec![], false);
        assert!(not_followed(&res), "{ws:?} cd sub: {:?}", res.outcomes);
    }
    // M1-52 round 8, finding 5.1: behind `env`, `nice` (external programs
    // that run `cd` in a child) or `command` spelled otherwise (not the
    // builtin), the `cd` can't move this shell: no mover, the cwd stays
    // known, and `/h/u/y` doesn't exist (no hit)
    for (kind, ws) in [
        (WrapperKind::Command, &[b"/usr/bin/command".as_slice()][..]),
        (WrapperKind::Command, &[b"COMMAND"]),
        (WrapperKind::Env, &[b"env"]),
        (WrapperKind::Nice, &[b"nice"]),
        (WrapperKind::Timeout, &[b"timeout", b"5"]),
    ] {
        let res = run(&[b"cd", b"sub"], vec![wrapper(kind, ws)], vec![], false);
        assert!(
            !unknown_cwd(&res) && !has_any_hard_deny(&res.outcomes),
            "{ws:?} cd sub: {:?}",
            res.outcomes
        );
    }
    // not followed: flags other than `-L`/`-P`, no operand or two, `-`,
    // a glob, and any `..` component
    for argv in [
        &[b"cd".as_slice(), b"-e", b"sub"][..],
        &[b"cd", b"-Pe", b"sub"],
        &[b"cd", b"-@", b"sub"],
        &[b"cd"],
        &[b"cd", b"-P"],
        &[b"cd", b"sub", b"sub"],
        &[b"cd", b"-"],
        &[b"cd", b"su*"],
        &[b"cd", b"sub/.."],
        &[b"cd", b"-P", b"sub/../sub"],
        &[b"cd", b"nope/../sub"],
    ] {
        let res = run(argv, vec![], vec![], false);
        assert!(not_followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // not followed: a redirect that may fail, a close (then a duplication
    // of the closed fd fails)
    for redirects in [
        vec![ModelRedirect::Read {
            target: unquoted(b"/missing"),
        }],
        vec![ModelRedirect::Write {
            target: unquoted(b"out"),
        }],
        vec![
            ModelRedirect::Close { fd: StdFd::Stdout },
            ModelRedirect::Dup {
                from: StdFd::Stderr,
                to: StdFd::Stdout,
            },
        ],
        vec![ModelRedirect::Close { fd: StdFd::Stderr }],
    ] {
        let res = run(&[b"cd", b"sub"], vec![], redirects.clone(), false);
        assert!(not_followed(&res), "{redirects:?}: {:?}", res.outcomes);
    }
}

/// M1-52 round 3 (§5, D-201), unit by unit, in `first; cat y`. `sub/y`
/// links to the key and there is no `/h/u/y`: after a followed `cd` into
/// `sub`, `cat y` is a HardDeny hit; after a unit that may move the cwd it
/// is `UnknownCwd` with no hit; after a plain command the cwd stays known
/// (no `UnknownCwd`, and `/h/u/y` doesn't exist: no hit).
#[test]
fn m1_52_r3_cd_allowlist_and_fail_closed_classification() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub");
    fs.add_symlink(b"/h/u/sub/y", b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/sub/afile");
    fs.add_symlink(b"/h/u/sub/dangling", b"/h/u/sub/nope");
    fs.set_dir_unreadable(b"/h/u/sub/locked", FsIoError::PermissionDenied);
    fs.add_symlink(b"/h/u/link_missing", b"sub/nonexistent/..");
    fs.add_symlink(b"/h/u/link_file", b"sub/afile/..");
    fs.add_symlink(b"/h/u/link_dangling", b"sub/dangling/..");
    fs.add_symlink(b"/h/u/link_locked", b"sub/locked/..");
    fs.add_symlink(b"/h/u/link_ok", b"sub");
    fs.mkdir_all(b"/h/u/+0");
    fs.mkdir_all(b"/h/u/+1");
    fs.add_symlink(b"/h/u/+0/y", b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/+1/y", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let words = |ws: &[&[u8]]| ws.iter().map(|w| unquoted(w)).collect::<Vec<_>>();
    // `first; cat y`, with whether P1 saw parentheses in the line
    let run = |argv: &[&[u8]], p1_parens: bool| {
        let first = unit(0, words(argv), vec![], Separator::Start, None);
        let name = if argv[0] == b"cd" { "cd" } else { "other" };
        resolve_command_targets_with_unread(
            &[
                first,
                unit(1, words(&[b"cat", b"y"]), vec![], Separator::Semi, None),
            ],
            &[reader_effects(name, argv.len()), reader_effects("cat", 2)],
            false,
            p1_parens,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(1))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };
    let followed = |res: &crate::policy::model::ResolvedCallPaths| {
        !unknown_cwd(res) && has_hard_deny(&res.outcomes, "credential-read")
    };
    let not_followed = |res: &crate::policy::model::ResolvedCallPaths| {
        unknown_cwd(res) && !has_any_hard_deny(&res.outcomes)
    };
    let kept = |res: &crate::policy::model::ResolvedCallPaths| {
        !unknown_cwd(res) && !has_any_hard_deny(&res.outcomes)
    };

    // followed: a link to a folder, as a plain operand
    let res = run(&[b"cd", b"link_ok"], false);
    assert!(followed(&res), "cd link_ok: {:?}", res.outcomes);

    // finding 1: a link whose target holds `..` after a missing component,
    // a file, a dangling link or a folder that can't be entered
    for link in [
        b"link_missing".as_slice(),
        b"link_file",
        b"link_dangling",
        b"link_locked",
    ] {
        let res = run(&[b"cd", link], false);
        assert!(not_followed(&res), "cd {link:?}: {:?}", res.outcomes);
    }
    // finding 2: the operand ends the options
    for argv in [
        &[b"cd".as_slice(), b"sub", b"-L"][..],
        &[b"cd", b"sub", b"-P"],
        &[b"cd", b"sub", b"--"],
        &[b"cd", b"-P", b"sub", b"-L"],
    ] {
        let res = run(argv, false);
        assert!(not_followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // finding 3: an operand that starts with `+` or `-`, after `--` too
    for argv in [
        &[b"cd".as_slice(), b"+0"][..],
        &[b"cd", b"+1"],
        &[b"cd", b"--", b"+0"],
        &[b"cd", b"--", b"-1"],
    ] {
        let res = run(argv, false);
        assert!(not_followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // finding 4: assignments, compound prefixes, `time` options, zsh's
    // modifiers before a visible `cd` (D-205 reads the command word past
    // them)
    for argv in [
        &[b"FOO=1".as_slice(), b"cd", b"sub"][..],
        &[b"CDPATH=/tmp", b"cd", b"sub"],
        &[b"A+=1", b"cd", b"sub"],
        &[b"!", b"cd", b"sub"],
        &[b"{", b"cd", b"sub"],
        &[b"if", b"cd", b"sub"],
        &[b"then", b"cd", b"sub"],
        &[b"else", b"cd", b"sub"],
        &[b"elif", b"cd", b"sub"],
        &[b"while", b"cd", b"sub"],
        &[b"until", b"cd", b"sub"],
        &[b"do", b"cd", b"sub"],
        &[b"time", b"cd", b"sub"],
        &[b"time", b"-p", b"cd", b"sub"],
        &[b"time", b"--", b"cd", b"sub"],
        &[b"noglob", b"cd", b"sub"],
        &[b"nocorrect", b"cd", b"sub"],
        &[b"-", b"cd", b"sub"],
        &[b"!", b"time", b"-p", b"builtin", b"cd", b"sub"],
    ] {
        let res = run(argv, false);
        assert!(not_followed(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // round 6, finding 1: a command word with live expansion or a glob, and
    // a function definition marked only by `{`, are outside the model (§3),
    // so they are assumed to move nothing (D-204): the cwd stays known (and
    // `/h/u/y` doesn't exist: no hit). D-205 (M1-52 round 7): `function f`,
    // `alias` and `trap` aren't on the closed list either, so they only set
    // state and keep the cwd known
    for argv in [
        &[b"function".as_slice(), b"f"][..],
        &[b"alias", b"f=cd sub"],
        &[b"trap", b"cd sub", b"DEBUG"],
        &[b"cd${IFS}sub".as_slice()][..],
        &[b"$X", b"sub"],
        &[b"$", b"sub"],
        &[b"`echo", b"cd`", b"sub"],
        &[b"c?", b"sub"],
        &[b"*", b"sub"],
        &[b"[c]d", b"sub"],
        &[b"f", b"{", b"cd", b"sub"],
    ] {
        let res = run(argv, false);
        assert!(kept(&res), "{argv:?}: {:?}", res.outcomes);
    }
    // with parentheses in the line, a function body opened by a compound
    // word, one with live expansion, and a word of the `cd` family that P1
    // didn't mark as coming right after a dropped parenthesis (an argument,
    // as `cd` in `b) $(echo cd) sub`) are outside the model or no command:
    // kept (round 6, finding 1; D-204). The marked forms (`f() cd sub`,
    // `case a in a) cd sub`) are below.
    for argv in [
        &[b"f".as_slice(), b"if", b"true"][..],
        &[b"f", b"while", b"true"],
        &[b"f", b"$X"],
        &[b"b", b"$", b"echo", b"cd", b"sub"],
    ] {
        let res = run(argv, true);
        assert!(kept(&res), "{argv:?} with parens: {:?}", res.outcomes);
    }
    // kept: a plain literal command outside the `cd` family, an external
    // wrapper P1 doesn't remove (`nohup eval …` runs a child), assignments
    // alone, globs that can't name the `cd` family, zsh's `=cmd` (an
    // external program), `select` (its body is in later units), the lone
    // `$` of `cat $(echo f)`, and a quoted `$`
    for (argv, parens) in [
        (&[b"echo".as_slice(), b"hi"][..], false),
        (&[b"echo", b"hi"], true),
        (&[b"nohup", b"eval", b"cd sub"], false),
        (&[b"X=cd"], false),
        (&[b"FOO=1", b"ls"], false),
        (&[b"!", b"ls"], false),
        (&[b"{", b"ls"], false),
        (&[b"time", b"-p", b"ls"], false),
        (&[b"f", b"cd", b"sub"], false),
        (&[b"c?t", b"f"], false),
        (&[b"/bin/ca*", b"f"], false),
        (&[b"[c]at", b"f"], false),
        (&[b"=cd", b"sub"], false),
        (&[b"select", b"x", b"in", b"a"], false),
        (&[b"cat", b"$", b"echo", b"f"], true),
    ] {
        let res = run(argv, parens);
        assert!(kept(&res), "{argv:?} (parens {parens}): {:?}", res.outcomes);
    }
    let mut quoted = unquoted(b"echo");
    quoted.extend_with_provenance(b"$X", ByteProvenance::SingleQuoted);
    let res = resolve_command_targets_with_unread(
        &[
            unit(0, vec![quoted], vec![], Separator::Start, None),
            unit(1, words(&[b"cat", b"y"]), vec![], Separator::Semi, None),
        ],
        &[reader_effects("other", 1), reader_effects("cat", 2)],
        false,
        false,
        CWD,
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("fits default budget");
    assert!(kept(&res), "echo'$X': {:?}", res.outcomes);

    // a word right after a parenthesis P1 dropped is outside the model
    // (D-204), so under D-205 it never makes the cwd unknown (M1-52 round
    // 7): `f() $(printf 'c%s' d) sub`, `b) $(printf …) sub`, `a) FOO=1 cd
    // sub`, `cat $(echo f)` and `case a in a) cat f` all keep it known, with
    // or without the line flag
    let run_words = |argv: &[&[u8]], after_paren: usize, p1_parens: bool| {
        let mut ws = words(argv);
        ws[after_paren].set_after_paren();
        resolve_command_targets_with_unread(
            &[
                unit(0, ws, vec![], Separator::Start, None),
                unit(1, words(&[b"cat", b"y"]), vec![], Separator::Semi, None),
            ],
            &[
                reader_effects("other", argv.len()),
                reader_effects("cat", 2),
            ],
            false,
            p1_parens,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    // a function body or a `case` arm whose marked word starts the `cd`
    // family (`f() cd sub`, `f() builtin cd sub`, `f() { cd sub; }`, `f() if
    // cd sub`, `case a in a) cd sub`): kept under D-205 (round 7; the round
    // 3 reading made them unknown); and a command word there with live
    // expansion or a glob (round 6, finding 1)
    for (argv, at) in [
        (&[b"a".as_slice(), b"FOO=1", b"cd", b"sub"][..], 1),
        (&[b"f", b"cd", b"sub"], 1),
        (&[b"f", b"builtin", b"cd", b"sub"], 1),
        (&[b"f", b"{", b"cd", b"sub"], 1),
        (&[b"f", b"if", b"cd", b"sub"], 1),
        (&[b"case", b"a", b"in", b"a", b"cd", b"sub"], 4),
        (&[b"f", b"$", b"printf", b"c%s", b"d", b"sub"], 1),
        (&[b"b", b"$", b"printf", b"c%s", b"d", b"sub"], 1),
        (&[b"a", b"!", b"time", b"-p", b"c?", b"sub"], 1),
        (&[b"f", b"`printf", b"cd`", b"sub"], 1),
    ] {
        for parens in [false, true] {
            let res = run_words(argv, at, parens);
            assert!(
                kept(&res),
                "{argv:?} after a paren at {at} (parens {parens}): {:?}",
                res.outcomes
            );
        }
    }
    for (argv, at) in [
        (&[b"cat".as_slice(), b"$", b"echo", b"f"][..], 2),
        (&[b"case", b"a", b"in", b"a", b"cat", b"f"], 4),
        (&[b"echo", b"hi"], 0),
    ] {
        let res = run_words(argv, at, true);
        assert!(
            kept(&res),
            "{argv:?} after a paren at {at}: {:?}",
            res.outcomes
        );
    }
}

/// M1-52 round 4, finding 1 (§8), as round 7 reworked it under D-205: a
/// command word that is a glob pattern is outside the model (D-204), never
/// read as a word it may match, so the matcher is gone and `is_pattern`
/// only tells a pattern from a literal word, in one pass however many
/// unclosed `[` it holds. A pattern is an unquoted `*` or `?`, or an
/// unquoted `[` with an unquoted `]` after it; a lone `[` (the `test`
/// builtin), `[[`, a quoted glob character and a `]` before any `[` are no
/// pattern.
#[test]
fn m1_52_r4_glob_reading_is_linear_and_a_superset() {
    use crate::policy::v4::paths::command::is_pattern;

    for word in [
        "[".repeat(25_000),
        "[a".repeat(12_500),
        "x[".repeat(12_500),
        format!("[{}", "a".repeat(24_999)),
        "]".repeat(25_000),
    ] {
        assert!(
            !is_pattern(&unquoted(word.as_bytes())),
            "{} bytes",
            word.len()
        );
    }
    let mut closed = "[".repeat(25_000);
    closed.push(']');
    for word in [
        closed,
        "[ab]".repeat(6_250),
        "[]c]d".to_owned(),
        "[[:alpha:]]d".to_owned(),
        "[c]ommand".to_owned(),
        "s?t".to_owned(),
        "c?".to_owned(),
        "*".to_owned(),
        "zz*".to_owned(),
        "/bin/ca*".to_owned(),
    ] {
        assert!(is_pattern(&unquoted(word.as_bytes())), "{word:?}");
    }
    for word in [b"[".as_slice(), b"[[", b"]]", b"cd", b"a]b[", b""] {
        assert!(!is_pattern(&unquoted(word)), "{word:?}");
    }
    let mut quoted = unquoted(b"c");
    quoted.extend_with_provenance(b"*?[a]", ByteProvenance::SingleQuoted);
    assert!(!is_pattern(&quoted), "a quoted glob is literal");
}

/// M1-52 round 4, findings 2 and 3, unit by unit.
/// - Finding 2 (§8): with 2,000 words each right after a dropped
///   parenthesis, every command position is read once, within the default
///   budget.
/// - Finding 3, as narrowed by round 6, finding 1, D-204 and D-205 (round
///   7): only a visible `cd` after a prefix (`exec -{a,} cd sub`) makes the
///   cwd unknown. zsh's `repeat`, `emulate`, `setopt`, `unsetopt` and
///   `autoload`, `shopt -s nullglob`, and `set` with `-J`, `-G`, an
///   `autocd`/`nullglob` name or a dynamic option are not on D-205's closed
///   list: they only set state, the cwd stays known and the hit stands. So
///   do a dynamic option of `command`, `builtin` or `time`, brace expansion
///   or a glob in command position (outside the model), `enable -n`,
///   `disable`, `set -`, `set a -J`, harmless `set` lines, braces in
///   operands and the reserved word `{`.
#[test]
fn m1_52_r4_linear_marks_and_more_forms_that_move_the_cwd() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub");
    fs.add_symlink(b"/h/u/y", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let words = |ws: &[&[u8]]| ws.iter().map(|w| unquoted(w)).collect::<Vec<_>>();
    // `first; cat y`, with the words at `marks` coming right after a
    // parenthesis P1 dropped
    let run = |first: Vec<Word>, marks: &[usize], p1_parens: bool| {
        let n = first.len();
        let mut first = first;
        for &m in marks {
            first[m].set_after_paren();
        }
        resolve_command_targets_with_unread(
            &[
                unit(0, first, vec![], Separator::Start, None),
                unit(1, words(&[b"cat", b"y"]), vec![], Separator::Semi, None),
            ],
            &[reader_effects("other", n), reader_effects("cat", 2)],
            false,
            p1_parens,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(1))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };

    // finding 2: `echo ) noglob ) noglob …`
    let mut argv = vec![unquoted(b"echo")];
    argv.extend((0..2_000).map(|_| unquoted(b"noglob")));
    let marks: Vec<usize> = (1..=2_000).collect();
    let res = run(argv, &marks, true).expect("each command position is read once");
    assert!(
        !unknown_cwd(&res) && has_hard_deny(&res.outcomes, "credential-read"),
        "echo ) noglob …: {:?}",
        res.outcomes
    );
    // and with a `set` whose harmless options are read up to a marked word
    let mut argv = vec![unquoted(b"set"), unquoted(b"-e")];
    for _ in 0..1_000 {
        argv.push(unquoted(b"set"));
        argv.push(unquoted(b"-e"));
    }
    let marks: Vec<usize> = (2..argv.len()).step_by(2).collect();
    let res = run(argv, &marks, true).expect("each command position is read once");
    assert!(!unknown_cwd(&res), "set -e ) set -e …: {:?}", res.outcomes);

    // finding 3: the cwd is unknown after a visible `cd` behind a prefix
    // option outside the model (the `cd` is on D-205's list, and isn't
    // followed). D-206 (M1-52 round 8): `y` is still resolved at the last
    // known cwd `/h/u`, where it links to the key: HardDeny
    let argv: &[&[u8]] = &[b"exec", b"-{a,}", b"cd", b"sub"];
    let res = run(words(argv), &[], false).expect("fits default budget");
    assert!(
        unknown_cwd(&res) && has_hard_deny(&res.outcomes, "credential-read"),
        "{argv:?}: {:?}",
        res.outcomes
    );
    // D-205 (M1-52 round 7): the forms rounds 4 and 6 read as moving the cwd
    // through zsh or bash state (`AUTO_CD`, `NULL_GLOB`, `repeat`,
    // `emulate -c`, `autoload`) aren't on the closed list, so they only set
    // state: the cwd stays known and the hit stands HardDeny, even where the
    // state they set would move the cwd (the line errs toward blocking).
    // Round 6, finding 1: a dynamic option of a prefix, brace expansion or a
    // glob in command position is outside the model (§3), so it is assumed
    // to move nothing (D-204). `enable -n` and `disable` only set state, a
    // lone `set -` ends the options, and `set a -J` sets `$1` and `$2`
    for argv in [
        &[b"repeat".as_slice(), b"1", b"cd", b"sub"][..],
        &[b"setopt", b"autocd"],
        &[b"unsetopt", b"noautocd"],
        &[b"emulate", b"zsh", b"-c", b"cd sub"],
        &[b"shopt", b"-s", b"nullglob"],
        &[b"autoload", b"-Uz", b"cd"],
        &[b"set", b"-o", b"autocd"],
        &[b"set", b"-o", b"AUTO_CD"],
        &[b"set", b"+o", b"noautocd"],
        &[b"set", b"-J"],
        &[b"set", b"-eJ"],
        &[b"set", b"-G"],
        &[b"set", b"-euo", b"pipefail", b"-J"],
        &[b"set", b"$X"],
        &[b"set", b"-o", b"$X"],
        &[b"set", b"-o", b"auto*"],
        &[b"command", b"set", b"-J"],
        &[b"command", b"-$X"],
        &[b"command", b"-$", b"printf", b"p c%s sub", b"d"],
        &[b"builtin", b"-$X"],
        &[b"time", b"-`echo", b"p`", b"cd"],
        &[b"{cd,sub}"],
        &[b"c{d,}", b"sub"],
        &[b"FOO=1", b"{cd,sub}"],
        &[b"{", b"{cd,sub}"],
        &[b"noglob", b"{cd,sub}"],
        &[b"[c]ommand", b"cd", b"sub"],
        &[b"[b]uiltin", b"cd", b"sub"],
        &[b"[s]et", b"-J"],
        &[b"enable", b"-n", b"cd"],
        &[b"disable", b"cd"],
        &[b"set", b"-"],
        &[b"set", b"a", b"-J"],
    ] {
        let res = run(words(argv), &[], false).expect("fits default budget");
        assert!(
            !unknown_cwd(&res) && has_hard_deny(&res.outcomes, "credential-read"),
            "{argv:?}: {:?}",
            res.outcomes
        );
    }
    // a `case` arm's brace expansion, right after the dropped `)`: outside
    // the model too (round 6, finding 1; D-204)
    let res = run(
        words(&[b"case", b"a", b"in", b"a", b"{cd,sub}"]),
        &[4],
        true,
    )
    .expect("fits default budget");
    assert!(
        !unknown_cwd(&res) && has_hard_deny(&res.outcomes, "credential-read"),
        "case a in a) {{cd,sub}}: {:?}",
        res.outcomes
    );

    // kept: the cwd stays known, so `cat y` reaches the key
    for argv in [
        &[b"set".as_slice(), b"-e"][..],
        &[b"set", b"-euo", b"pipefail"],
        &[b"set", b"+x"],
        &[b"set", b"-v"],
        &[b"set", b"-o", b"errexit"],
        &[b"set", b"-o", b"ERR_EXIT"],
        &[b"set", b"+o", b"nounset"],
        &[b"set"],
        &[b"set", b"--", b"-J", b"$X", b"*"],
        &[b"set", b"a", b"b"],
        &[b"cat", b"{a,b}"],
        &[b"{", b"ls"],
        &[b"command", b"-p", b"ls"],
        &[b"[c]at", b"f"],
    ] {
        let res = run(words(argv), &[], false).expect("fits default budget");
        assert!(
            !unknown_cwd(&res) && has_hard_deny(&res.outcomes, "credential-read"),
            "{argv:?}: {:?}",
            res.outcomes
        );
    }
}

/// M1-52 round 4, the in-line half of the forms found while reading
/// finding 3: after a unit that may set shell state that can redirect a
/// `cd` (§3's pattern for `HOME`), a later `cd sub` isn't followed, so `cat
/// y` (`sub/y` links to the key) is Unread at an unknown cwd. D-206 (M1-52
/// round 8): `y` is also resolved at the last known cwd `/h/u`, where it
/// links to the key too, so those rows are HardDeny as well; `unknown` still
/// tells them from the followed ones. A plain
/// command or a harmless `set` before it keeps the `cd` followed. With no
/// `cd`, the cwd stays known after every state setter: D-205 (M1-52 round
/// 7) keeps element assignments and the forms that may assign one or turn
/// on `AUTO_CD` or `NULL_GLOB` (`options[autocd]=on`, `functions[ls]=…`,
/// `set -J`) off the closed list of movers, as round 6, finding 1 did a
/// plain `NAME=value`, a glob command word and `export X=1`, `printf -v X
/// z`, `hash -r`.
#[test]
fn m1_52_r4_state_set_earlier_blocks_a_later_cd() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub");
    fs.add_symlink(b"/h/u/sub/y", b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/y", b"/h/u/.ssh/id_rsa");
    let prot = default_protected(&fs);
    let words = |ws: &[&[u8]]| ws.iter().map(|w| unquoted(w)).collect::<Vec<_>>();
    // `first; cd sub; cat y`, or `first; cat y` without the `cd`; P3 gives
    // `first` the tool name `tool` (none for a tool outside §6's table);
    // with `text_args`, `first`'s operands are text, not paths
    let run_full = |argv: &[&[u8]], with_cd: bool, tool: Option<&'static str>, text_args: bool| {
        let mut units = vec![unit(0, words(argv), vec![], Separator::Start, None)];
        let mut first = reader_effects("other", argv.len());
        first.tool_name = tool;
        if text_args {
            for role in first.roles.iter_mut().skip(1) {
                *role = OperandRole::Text;
            }
        }
        let mut effects = vec![first];
        if with_cd {
            units.push(unit(
                1,
                words(&[b"cd", b"sub"]),
                vec![],
                Separator::Semi,
                None,
            ));
            effects.push(reader_effects("cd", 2));
        }
        let last = units.len();
        units.push(unit(
            last,
            words(&[b"cat", b"y"]),
            vec![],
            Separator::Semi,
            None,
        ));
        effects.push(reader_effects("cat", 2));
        let res = resolve_command_targets_with_unread(
            &units,
            &effects,
            false,
            false,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget");
        let unknown = res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(last))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        });
        (
            unknown,
            has_hard_deny(&res.outcomes, "credential-read"),
            res,
        )
    };
    let run_as = |argv: &[&[u8]], with_cd: bool, tool: Option<&'static str>| {
        run_full(argv, with_cd, tool, false)
    };
    let run = |argv: &[&[u8]], with_cd: bool| run_as(argv, with_cd, Some("other"));

    // the `cd` isn't followed
    for argv in [
        &[b"CDPATH=/tmp".as_slice()][..],
        &[b"FOO=1", b"true"],
        &[b"export", b"CDPATH=/tmp"],
        &[b"declare", b"CDPATH=/tmp"],
        &[b"typeset", b"CDPATH=/tmp"],
        &[b"local", b"CDPATH=/tmp"],
        &[b"readonly", b"CDPATH=/tmp"],
        &[b"read", b"CDPATH"],
        &[b"printf", b"-v", b"CDPATH", b"/tmp"],
        &[b"let", b"X=1"],
        &[b"unset", b"CDPATH"],
        &[b"unalias", b"cd"],
        &[b"hash", b"-r"],
        &[b"zmodload", b"zsh/parameter"],
        &[b"builtin", b"export", b"CDPATH=/tmp"],
        &[b"options[autocd]=on"],
        &[b"functions[cd]=:"],
        &[b"BASH_ALIASES[cd]=:"],
        &[b"cdpath+=(/tmp)"],
        &[b"c?t", b"f"],
        &[b"[e]xport", b"CDPATH=/tmp"],
        &[b"set", b"-J"],
        &[b"setopt", b"autocd"],
        &[b"alias", b"cd=:"],
        // round 5, finding 2: zsh's `print -v`, and a `printf` whose first
        // word is a glob that may match a file `-v`
        &[b"print", b"-v", b"CDPATH", b"/tmp"],
        &[b"print", b"-r", b"-v", b"CDPATH", b"/tmp"],
        &[b"[p]rint", b"-v", b"CDPATH", b"/tmp"],
        &[b"printf", b"?v", b"CDPATH", b"/tmp"],
    ] {
        let (unknown, hit, res) = run(argv, true);
        // D-206: the hit at the last known cwd `/h/u` stands
        assert!(unknown && hit, "{argv:?}; cd sub: {:?}", res.outcomes);
    }
    // followed: nothing before the `cd` may set such state
    for argv in [
        &[b"ls".as_slice()][..],
        &[b"true"],
        &[b"echo", b"CDPATH=/tmp"],
        &[b"printf", b"%s", b"x"],
        &[b"printf", b"--", b"-v"],
        &[b"set", b"-e"],
        &[b"set", b"-euo", b"pipefail"],
        &[b"set", b"--", b"a"],
        &[b"command", b"-p", b"ls"],
        // the `test` builtin `[`: a `[` with no `]` is no pattern
        &[b"[", b"-d", b"sub", b"]"],
    ] {
        let (unknown, hit, res) = run(argv, true);
        assert!(!unknown && hit, "{argv:?}; cd sub: {:?}", res.outcomes);
    }
    // the shell's `set` is no tool of §6's table, so P3 gives it no tool
    // name, as in the gate's own path (round 4 verification): a harmless
    // `set` still writes no file, so it is no earlier writer and the `cd`
    // is followed. With an option that sets state, it isn't (that `cd`, on
    // D-205's list, then makes the cwd unknown).
    for argv in [
        &[b"set".as_slice(), b"-e"][..],
        &[b"set", b"-euo", b"pipefail"],
        &[b"set", b"-o", b"errexit"],
        &[b"set", b"+x"],
        &[b"set", b"--", b"a"],
    ] {
        let (unknown, hit, res) = run_as(argv, true, None);
        assert!(
            !unknown && hit,
            "{argv:?} (no tool name); cd sub: {:?}",
            res.outcomes
        );
    }
    for argv in [&[b"set".as_slice(), b"-J"][..], &[b"set", b"-o", b"autocd"]] {
        let (unknown, hit, res) = run_as(argv, true, None);
        // D-206: the hit at the last known cwd `/h/u` stands
        assert!(
            unknown && hit,
            "{argv:?} (no tool name); cd sub: {:?}",
            res.outcomes
        );
    }
    // round 5, finding 5: a long `set -o` name is folded into a fixed
    // 8-byte buffer, with no allocation. 100 KiB of `_` then `errexit`
    // folds to `errexit` (harmless: followed); 100 KiB of `a`, and
    // `pipefailx` (9 bytes), are longer than any safe name (not followed).
    // `set`'s operands are text here, so only the reading of `set` is
    // tested, within the default budget.
    let long_safe = [vec![b'_'; 100 * 1024], b"errexit".to_vec()].concat();
    let long_unsafe = vec![b'a'; 100 * 1024];
    let (unknown, hit, res) = run_full(
        &[b"set".as_slice(), b"-o", long_safe.as_slice()],
        true,
        None,
        true,
    );
    assert!(
        !unknown && hit,
        "set -o <long errexit>; cd sub: {:?}",
        res.outcomes
    );
    for name in [long_unsafe.as_slice(), b"pipefailx"] {
        let (unknown, hit, res) = run_full(&[b"set".as_slice(), b"-o", name], true, None, true);
        // D-206: the hit at the last known cwd `/h/u` stands
        assert!(
            unknown && hit,
            "set -o <{} bytes>; cd sub: {:?}",
            name.len(),
            res.outcomes
        );
    }

    // without a `cd`, the cwd stays known and the hit stands after every
    // one of them. D-205 (M1-52 round 7): an element assignment, a builtin
    // assigning a name with a `[`, a glob or a special hash, `set
    // -J`/`-G`/`-o autocd`, `shopt -s autocd`, `enable -f`, `setopt autocd`,
    // `print -v 'options[autocd]'`, `printf ?v …` aren't on the closed list
    // of movers, so they only set state; rounds 4 to 6 made the cwd unknown
    // after them. Likewise a plain assignment, a prefix assignment, a glob
    // command word (outside the model: assumed to move nothing, D-204), and
    // the other state setters (round 6, finding 1: these set state, so a
    // later `cd` isn't followed, but with no `cd` the cwd stays known). The
    // first unit's own words name nothing protected (its operands resolve
    // at the cwd it starts in: `y` would be the key)
    for argv in [
        &[b"options[autocd]=on".as_slice()][..],
        &[b"functions[ls]=cd sub"],
        &[b"read", b"functions[ls]"],
        &[b"export", b"options[autocd]=on"],
        &[b"typeset", b"-f", b"ls"],
        &[b"declare", b"-A", b"functions"],
        &[b"set", b"-J"],
        &[b"set", b"-G"],
        &[b"set", b"-o", b"auto_cd"],
        &[b"set", b"-o", b"NULL_GLOB"],
        &[b"shopt", b"-s", b"autocd"],
        &[b"enable", b"-f", b"x.so", b"cd"],
        &[b"setopt", b"autocd"],
        &[b"print", b"-v", b"options[autocd]", b"on"],
        &[b"print", b"-v", b"functions[ls]", b"cd sub"],
        &[b"printf", b"-v", b"aliases", b"x"],
        &[b"printf", b"?v", b"X", b"z"],
        &[b"X=1"],
        &[b"FOO=1", b"true"],
        &[b"c?t", b"f"],
        &[b"[c]at", b"f"],
        &[b"[e]xport", b"CDPATH=/tmp"],
        &[b"export", b"X=1"],
        &[b"printf", b"-v", b"X", b"z"],
        &[b"printf", b"-v", b"X", b"1"],
        &[b"print", b"-v", b"CDPATH", b"/tmp"],
        &[b"print", b"hello"],
        &[b"unset", b"X"],
        &[b"hash", b"-r"],
        &[b"set", b"-f"],
        &[b"set", b"foo", b"-J"],
        &[b"set", b"-o", b"cdablevars"],
        &[b"shopt", b"-s", b"cdable_vars"],
        &[b"shopt", b"-u", b"autocd"],
        &[b"enable", b"-n", b"cd"],
        &[b"read", b"CDPATH"],
        &[b"let", b"X=1"],
    ] {
        let (unknown, hit, res) = run(argv, false);
        assert!(!unknown && hit, "{argv:?}: {:?}", res.outcomes);
    }
    // with a `cd` after them, those state setters still stop it (round 6,
    // finding 1: `sets_state` is kept for every one), and `set foo -J`,
    // whose `-J` is a positional parameter, and `print hello` set nothing
    for argv in [
        &[b"set".as_slice(), b"-f"][..],
        &[b"shopt", b"-s", b"cdable_vars"],
        &[b"shopt", b"-u", b"autocd"],
        &[b"enable", b"-n", b"cd"],
    ] {
        let (unknown, hit, res) = run(argv, true);
        // D-206: the hit at the last known cwd `/h/u` stands
        assert!(unknown && hit, "{argv:?}; cd sub: {:?}", res.outcomes);
    }
    for argv in [
        &[b"set".as_slice(), b"foo", b"-J"][..],
        &[b"print", b"hello"],
    ] {
        let (unknown, hit, res) = run(argv, true);
        assert!(!unknown && hit, "{argv:?}; cd sub: {:?}", res.outcomes);
    }
}

/// M1-52 round 8, D-206 (amends D-201): when the cwd becomes unknown the
/// shell may still be in the last folder the model knew, so a later
/// relative operand or redirect target is also resolved there. A hard-deny
/// hit there stays (`x` links to the key at `/h/u`; a write to
/// `.ssh/id_rsa`); otherwise the part is only `Unread(UnknownCwd)` (`q`
/// names nothing protected). The last known cwd is recorded for each unit
/// resolved at an unknown cwd. A `cd` the model follows moves resolution
/// and records nothing (`sub/x` doesn't exist: no hit, no false block).
#[test]
fn m1_52_r8_d206_last_known_cwd_keeps_hard_deny_hits() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_symlink(b"/h/u/x", b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/sub");
    let prot = default_protected(&fs);
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    let run = |units: Vec<CommandUnit>, effs: Vec<ToolEffects>| {
        resolve_command_targets(
            &units,
            &effs,
            CWD,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let unknown_cwd = |res: &crate::policy::model::ResolvedCallPaths| {
        res.outcomes.iter().any(|r| {
            r.part == PartId::Unit(UnitIndex(1))
                && r.outcome == PartOutcome::Unread(UnreadReason::UnknownCwd)
        })
    };
    let cd = |dir: &[u8]| {
        unit(
            0,
            vec![unquoted(b"cd"), unquoted(dir)],
            vec![],
            Separator::Start,
            None,
        )
    };
    let cat = |file: &[u8]| {
        unit(
            1,
            vec![unquoted(b"cat"), unquoted(file)],
            vec![],
            Separator::Semi,
            None,
        )
    };

    // `cd nope; cat x`: the `cd` fails, the shell stays in `/h/u`
    let res = run(
        vec![cd(b"nope"), cat(b"x")],
        vec![cd_eff.clone(), reader_effects("cat", 2)],
    );
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
    assert!(
        res.unit_last_known_cwds
            .contains(&(UnitIndex(1), b"/h/u".to_vec(), b"/h/u".to_vec())),
        "{:?}",
        res.unit_last_known_cwds
    );

    // `cd nope; echo hi > .ssh/id_rsa`: a redirect target, written
    let res = run(
        vec![
            cd(b"nope"),
            unit(
                1,
                vec![unquoted(b"echo"), unquoted(b"hi")],
                vec![ModelRedirect::Write {
                    target: unquoted(b".ssh/id_rsa"),
                }],
                Separator::Semi,
                None,
            ),
        ],
        vec![cd_eff.clone(), reader_effects("echo", 2)],
    );
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );

    // `cd nope; cat q`: nothing protected at the last known cwd
    let res = run(
        vec![cd(b"nope"), cat(b"q")],
        vec![cd_eff.clone(), reader_effects("cat", 2)],
    );
    assert!(unknown_cwd(&res), "{:?}", res.outcomes);
    assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);

    // `cd sub; cat x`: followed, read at `/h/u/sub`, nothing recorded
    let res = run(
        vec![cd(b"sub"), cat(b"x")],
        vec![cd_eff, reader_effects("cat", 2)],
    );
    assert!(!unknown_cwd(&res), "{:?}", res.outcomes);
    assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);
    assert!(
        res.unit_last_known_cwds.is_empty(),
        "{:?}",
        res.unit_last_known_cwds
    );
}

/// M1-52 round 5, finding 5, as round 7 reworked the reading under D-205
/// (§8: "Every stage charges it before doing the work"): the command-word
/// reading charges its seven passes over a word (two assignment forms, two
/// each; expansion, brace and pattern, one each) before any runs. On a 128
/// KiB command word that ends in `*` (a pattern: outside the model, so the
/// reading stops there with no other charge), a zero budget, or one unit
/// short of `7 × len + 1`, is Exhausted, not an answer after an uncharged
/// scan; `7 × len + 1` units is exactly enough, and the answer is "keeps
/// the cwd known, sets state".
#[test]
fn m1_52_r5_glob_reading_charges_before_its_scan() {
    use crate::policy::v4::paths::command::{FunctionDefs, command_word_moves};

    let fs = FakeFs::new();
    let prot = default_protected(&fs);
    let len = 128 * 1024;
    let mut bytes = vec![b'a'; len - 1];
    bytes.push(b'*');
    let argv = vec![unquoted(&bytes)];
    let need = 7 * len as u64 + 1;
    for units in [0, need - 1] {
        let mut budget = ComputeBudget::new(units, 0);
        let mut sets_state = false;
        assert!(
            command_word_moves(
                &argv,
                &prot.folds,
                None,
                &mut FunctionDefs::default(),
                &mut sets_state,
                &mut budget
            )
            .is_err(),
            "{units} units: a scan ran uncharged"
        );
    }
    let mut budget = ComputeBudget::new(need, 0);
    let mut sets_state = false;
    assert_eq!(
        command_word_moves(
            &argv,
            &prot.folds,
            None,
            &mut FunctionDefs::default(),
            &mut sets_state,
            &mut budget
        ),
        Ok(false)
    );
    assert!(sets_state);
    assert_eq!(budget.remaining_units(), 0);
}

/// M1-52 round 9, finding 3 (§5, D-206): a recursive reader's relative
/// root at an unknown cwd is still an explicit root, so no implicit-root
/// walk of the last known cwd runs for it; with no explicit root the
/// implicit root is still walked at the last known cwd, and its hard-deny
/// hits stand. Shown at a last known cwd that isn't S8-exempt (§11 item 12
/// exempts home): `/h/u/proj`, holding `key_link` to the key. `cd nope; rg
/// -L x` follows the link (§5 followed links, no filter): HardDeny
/// credential-read. `cd nope; rg -L x clean` walks only `clean`, which
/// holds no link: no hard deny, so the project was not walked. (Round 10,
/// finding 5: a first half at `/h/u`, home, proved nothing, since a walk of
/// home gives no hard deny; removed. Plain `rg` follows no link below its
/// root: §5, D-139.)
#[test]
fn m1_52_r9_f3_a_relative_recursive_root_at_an_unknown_cwd_is_explicit() {
    let mut cd_eff = reader_effects("cd", 2);
    cd_eff.cd_target_operand = Some(1);
    // the implicit root at a last known cwd that isn't S8-exempt
    let proj: &[u8] = b"/h/u/proj";
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.mkdir_all(b"/h/u/proj/clean");
    fs.add_symlink(b"/h/u/proj/key_link", b"/h/u/.ssh/id_rsa");
    let prot = build_protected_set(
        HOME,
        proj,
        vec![b"/h/u/.local/share/atrium".to_vec()],
        vec![b"/h/u/.config/atrium".to_vec()],
        FoldRules::REV4,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::with_default_limits(),
    )
    .expect("build_protected_set fits default budget");
    // `rg -L <pattern> [root]`
    let rg_follow = |argv_len: usize| {
        let mut e = reader_effects("rg", argv_len);
        e.roles[1] = OperandRole::Flag;
        e.roles[2] = OperandRole::Pattern;
        e.reads_recursively = true;
        e.links = LinkPolicy {
            at_root: true,
            below_root: true,
        };
        e
    };
    let run = |argv: Vec<Word>| {
        let n = argv.len();
        resolve_command_targets(
            &[
                unit(
                    0,
                    vec![unquoted(b"cd"), unquoted(b"nope")],
                    vec![],
                    Separator::Start,
                    None,
                ),
                unit(1, argv, vec![], Separator::Semi, None),
            ],
            &[cd_eff.clone(), rg_follow(n)],
            proj,
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .expect("fits default budget")
    };
    let res = run(vec![unquoted(b"rg"), unquoted(b"-L"), unquoted(b"x")]);
    assert!(
        has_hard_deny(&res.outcomes, "credential-read"),
        "{:?}",
        res.outcomes
    );
    let res = run(vec![
        unquoted(b"rg"),
        unquoted(b"-L"),
        unquoted(b"x"),
        unquoted(b"clean"),
    ]);
    assert!(!has_any_hard_deny(&res.outcomes), "{:?}", res.outcomes);
}

/// M1-52 round 9, finding 4 (§8: linear in the line): each `-c` scope's
/// function set charges a growth by its own names only. After a function
/// with a 100,000-byte name in the line's scope, recording `function a` in
/// another scope costs a few units, not the other scope's 100,000 bytes;
/// 250 such scopes fit a budget far below 250 × 100,000.
#[test]
fn m1_52_r9_f4_function_sets_charge_their_own_scope() {
    use crate::policy::v4::paths::command::{FunctionDefs, command_word_moves};

    let fs = FakeFs::new();
    let prot = default_protected(&fs);
    let mut functions = FunctionDefs::default();
    let long = vec![b'a'; 100_000];
    let mut sets_state = false;
    assert_eq!(
        command_word_moves(
            &[unquoted(b"function"), unquoted(&long)],
            &prot.folds,
            None,
            &mut functions,
            &mut sets_state,
            &mut ComputeBudget::with_default_limits(),
        ),
        Ok(false)
    );
    let mut budget = ComputeBudget::new(250 * 10_000, 1 << 24);
    for k in 1..=250 {
        let mut sets_state = false;
        assert_eq!(
            command_word_moves(
                &[unquoted(b"function"), unquoted(b"a")],
                &prot.folds,
                Some(UnitIndex(k)),
                &mut functions,
                &mut sets_state,
                &mut budget,
            ),
            Ok(false),
            "scope {k}: a growth charged another scope's names"
        );
    }
}

/// The units and effects of `;`-separated plain words, as P1 and P3 read
/// them.
fn read_plain(line: &str) -> (Vec<CommandUnit>, Vec<ToolEffects>) {
    let mut budget = ComputeBudget::with_default_limits();
    let units: Vec<CommandUnit> = line
        .split(';')
        .enumerate()
        .map(|(n, part)| {
            let argv = part.split_whitespace().map(|w| unquoted(w.as_bytes()));
            let sep = [Separator::Start, Separator::Semi][n.min(1)];
            unit(n, argv.collect(), vec![], sep, None)
        })
        .collect();
    let effects = units
        .iter()
        .map(|u| crate::policy::v4::tools::classify_unit(u, &FoldRules::REV4, &mut budget).unwrap())
        .collect();
    (units, effects)
}

/// Issue 122: a search with an unknown option whose tree the call's own pass
/// read is not walked again, and its hits are kept once each, however many
/// words name the same file.
#[test]
fn issue122_the_second_reading_repeats_nothing() {
    use crate::policy::model::{DirEntry, PathMetadata};
    use std::cell::Cell;

    struct Counting(FakeFs, Cell<usize>);
    impl PathResolver for Counting {
        fn stat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.0.stat(path, caps, budget)
        }
        fn lstat(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<PathMetadata, ResolveError> {
            self.0.lstat(path, caps, budget)
        }
        fn read_link(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.0.read_link(path, caps, budget)
        }
        fn canonicalize(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<u8>, ResolveError> {
            self.0.canonicalize(path, caps, budget)
        }
        fn read_dir(
            &self,
            path: &[u8],
            caps: &mut FsCaps,
            budget: &mut ComputeBudget,
        ) -> Result<Vec<DirEntry>, ResolveError> {
            if path == b"/h/u/proj/src/deep" {
                self.1.set(self.1.get() + 1);
            }
            self.0.read_dir(path, caps, budget)
        }
    }

    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/src/deep/main.rs");
    fs.add_symlink(b"/h/u/proj/klink", b"/h/u/.ssh/id_rsa");
    let fs = Counting(fs, Cell::new(0));
    let prot = default_protected(&fs);
    let run = |line: &str| {
        let (units, effects) = read_plain(line);
        fs.1.set(0);
        let out = resolve_command_targets(
            &units,
            &effects,
            b"/h/u/proj",
            &prot,
            &fs,
            &mut FsCaps::with_default_limits(),
            &mut ComputeBudget::with_default_limits(),
        )
        .unwrap();
        (out, fs.1.get())
    };
    // the tree named and the cwd it is in, once each
    let known = run("rg foo src").1 + run("rg foo").1;
    assert_eq!(run("rg --zz foo src").1, known);
    // recursion only in doubt is a walk the call's own pass didn't make
    assert!(run("grep -kr foo src").1 > run("grep -k foo src").1);
    // (this is the reading that follows a `cd` past `--zz`.) It leaves what
    // is in front of the `cd` to the first one
    assert_eq!(run("grep -kr foo src; cd src; git --zz log").1, 0);
    assert!(run("cd src; git --zz log; grep -kr foo deep").1 > 0);

    let words: String = (1..60)
        .map(|n| format!(" -m{}klink", "./".repeat(n)))
        .collect();
    let (out, _) = run(&format!("rg --zz foo{words}"));
    let hits = out.outcomes.iter().filter(
        |r| matches!(&r.outcome, PartOutcome::HardDenyHit(h) if h.source == HitSource::SearchWord),
    );
    assert_eq!(hits.count(), 1);
}

/// The whole evaluation of `line` at `/h/u`, which decides whether there is a
/// second reading.
fn issue122_evaluate(
    fs: &FakeFs,
    preset: atrium_protocol::policy::Preset,
    line: &str,
) -> crate::policy::model::CallEvaluation {
    use std::path::Path;

    let check = atrium_agents::ToolCheck {
        call_id: None,
        kind: atrium_protocol::agent::ToolKind::Execute,
        name: "Bash".into(),
        title: None,
        input: serde_json::json!({ "command": line }),
        subject: atrium_protocol::policy::ToolSubject::Command {
            line: line.into(),
            cwd: None,
        },
        turn: 1,
    };
    let input = crate::PolicyInput {
        check: &check,
        thread: &atrium_protocol::thread::ThreadId("t1".into()),
        provider: atrium_protocol::agent::Provider::Claude,
        preset,
        cwd: Path::new("/h/u"),
        home: Path::new("/h/u"),
        atrium_data_paths: &[],
        atrium_protected_paths: &[],
        resolved_paths: &[],
        folder: None,
        git_dirs: &[],
        workspace_id: None,
    };
    crate::policy::v4::evaluate::evaluate_call(&input, &[], &default_protected(fs), fs)
}

/// Issue 122, round 4, finding 2: what the second reading finds is recorded
/// only when it denies in the call's preset. The first one doesn't know the
/// folder of `sub/klink`, so it records the same whatever is there.
#[test]
fn issue122_a_second_reading_records_only_denies() {
    use crate::PolicyVerdict;
    use crate::policy::model::CallOutcome;
    use atrium_protocol::policy::Preset;

    let at = |link: &[u8]| {
        let mut fs = FakeFs::new();
        fs.add_file(b"/h/u/.ssh/id_rsa");
        fs.add_file(b"/h/u/proj/README.md");
        fs.add_symlink(b"/h/u/proj/sub/klink", link);
        fs
    };
    let (key, harmless) = (at(b"/h/u/.ssh/id_rsa"), at(b"/h/u/proj/README.md"));
    let line = "cd proj && git --zz-unknown log; rg sub/klink README.md";
    let first: CallOutcome = issue122_evaluate(&harmless, Preset::FullAccess, line).outcome;
    let full = issue122_evaluate(&key, Preset::FullAccess, line);
    assert_eq!(full.outcome, first);
    assert_eq!(full.verdict, PolicyVerdict::Ask);
    // in Home the word denies
    let home = issue122_evaluate(&key, Preset::Home, line);
    let id = "credential-read";
    assert_eq!(home.verdict, PolicyVerdict::HardDeny { id });
}

/// Issue 122, round 4, finding 1: on macOS a name of up to 765 bytes may be
/// there, unless it is ASCII. The units of the name as written don't tell:
/// a decomposed one finds a file with fewer.
#[test]
fn issue122_the_longest_name() {
    let mut budget = ComputeBudget::with_default_limits();
    let mut too_long = |name: &[u8]| {
        crate::policy::v4::paths::command::longer_than_a_name(name, &mut budget).unwrap()
    };
    // the most of each that may be a name, in at most 255 or 765 bytes
    for (c, most) in [
        ("a", 255),
        ("é", 382),
        ("e\u{301}", 255),
        ("あ", 255),
        ("😀", 191),
    ] {
        assert!(!too_long(c.repeat(most).as_bytes()), "{most} x {c}");
        let more = most + 1;
        assert!(too_long(c.repeat(more).as_bytes()), "{more} x {c}");
    }
    assert!(!too_long(format!("{}é", "a".repeat(254)).as_bytes()));
    assert!(!too_long(&[0xff; 256]));
    assert!(!too_long(&[0xff; 765]));
    assert!(too_long(&[0xff; 766]));
    // only a name between the limits is read, and charged for
    let cost = |bytes: usize| {
        let mut budget = ComputeBudget::with_default_limits();
        let before = budget.remaining_units();
        crate::policy::v4::paths::command::longer_than_a_name(&vec![b'a'; bytes], &mut budget)
            .unwrap();
        before - budget.remaining_units()
    };
    assert_eq!([255, 256, 765, 766].map(cost), [0, 256, 765, 0]);
}

/// Issue 122, round 3, finding 2: whatever shells a line nests, its two
/// readings have one extra budget in all for the searches in doubt.
#[test]
fn issue122_at_most_one_extra_budget() {
    use crate::policy::v4::paths::command::EXTRA_BUDGETS;

    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/proj/src/deep/main.rs");
    let given = |line: &str| {
        EXTRA_BUDGETS.take();
        issue122_evaluate(&fs, atrium_protocol::policy::Preset::FullAccess, line);
        EXTRA_BUDGETS.take()
    };
    let one = limits::COMPUTE_BUDGET_UNITS;
    let git = "git --zz-unknown log";
    let search = "rg --zz -g '*.rs' foo .";
    for (want, line) in [
        // the shell around `sh -c` stays where it is
        (vec![one], format!("sh -c 'cd proj'; {git}; {search}")),
        (
            vec![one],
            format!("sh -c 'sh -c \"cd proj\"'; {git}; {search}"),
        ),
        (
            vec![one],
            format!("sh -c 'cd proj'; sh -c 'cd proj/src'; {git}; {search}"),
        ),
        // (a second one could have the other half: it has nothing to search)
        (
            vec![one / 2],
            format!("sh -c 'cd proj; sh -c \"cd src\"'; {git}; {search}"),
        ),
        // a shell inside is where the one around it went
        (
            vec![one / 2; 2],
            format!("sh -c 'cd proj; sh -c \"rg --zz foo\"'; {git}; {search}"),
        ),
        (
            vec![one / 2; 2],
            format!("cd proj; sh -c 'cd src; rg --zz foo'; {git}; {search}"),
        ),
        (vec![one / 2; 2], format!("cd proj && {git}; {search}")),
        // nothing to search behind the `cd`
        (vec![one / 2], format!("{search}; cd proj && {git}")),
        (vec![one], format!("{git}; {search}")),
    ] {
        assert_eq!(given(&line), want, "{line}");
    }
}

/// Issue 122, round 1, finding 6: D-P011's budget shrinks for good to an
/// eighth of what the call has left at a word, so a costly unit before the
/// search leaves it less. The units are far from both ends of the range
/// (350,000 to 410,000) in which only that runs it out.
#[test]
fn issue122_d_p011_has_less_after_a_costly_unit() {
    let mut fs = FakeFs::new();
    fs.add_file(b"/h/u/.ssh/id_rsa");
    fs.add_file(b"/h/u/proj/src/main.rs");
    let prot = default_protected(&fs);
    let files: String = (0..300).map(|n| format!(" f{n}")).collect();
    let words: String = (0..200).map(|n| format!(" -e w{n}")).collect();
    let (units, effects) = read_plain(&format!("cat{files}; rg{words} src"));
    let out = resolve_command_targets(
        &units,
        &effects,
        b"/h/u/proj",
        &prot,
        &fs,
        &mut FsCaps::with_default_limits(),
        &mut ComputeBudget::new(380_000, 1 << 23),
    )
    .unwrap();
    let ran_out = out.outcomes.iter().any(|r| {
        matches!(r.outcome, PartOutcome::Exhausted(_))
            && matches!(
                r.part,
                PartId::Operand {
                    unit: UnitIndex(1),
                    ..
                }
            )
    });
    assert!(ran_out, "{:?}", out.outcomes);
}
