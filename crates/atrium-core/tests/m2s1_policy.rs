//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Policy: S1 [D-013]. rev 4's and D-218's suites stay unchanged.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-06's, which
//! un-ignores each one as it implements it (contract §8).

/// S1: every row x preset x {contained, outside, symlinked out, move across, `.git`, nested `.git`}, with and without a covering rule.
#[test]
#[ignore = "M2S1-06"]
fn s1_table_rows_by_preset_and_path_kind() {
    unimplemented!("M2S1-06")
}

/// S1: Store hit, Unread (program) and unscoped Any rules authorize as rev 4 §1 step 6 says.
#[test]
#[ignore = "M2S1-06"]
fn s1_covering_rules_keep_rev4_authority() {
    unimplemented!("M2S1-06")
}

/// S1: D-218/D-219: any directory change is at least Ask and not rememberable.
#[test]
#[ignore = "M2S1-06"]
fn s1_directory_change_floor_holds() {
    unimplemented!("M2S1-06")
}

/// §3.4: thread, then workspace or Home, then global (needs the `RuleScope::Workspace` change request).
#[test]
#[ignore = "M2S1-06"]
fn s1_workspace_rule_scope_precedence() {
    unimplemented!("M2S1-06")
}
