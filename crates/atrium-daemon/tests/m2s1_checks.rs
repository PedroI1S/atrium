//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: checks (S2, S12).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

/// S12.
#[test]
#[ignore = "M2S1-07a"]
fn s12_failed_after_turn_reaches_the_inbox_once() {
    unimplemented!("M2S1-07a")
}

/// S12.
#[test]
#[ignore = "M2S1-07a"]
fn s12_turn_started_and_mark_read_clear() {
    unimplemented!("M2S1-07a")
}

/// §3.7: `checks: None` runs every check; a selection sets `complete` only if it names all.
#[test]
#[ignore = "M2S1-07a"]
fn run_checks_selection_and_complete() {
    unimplemented!("M2S1-07a")
}
