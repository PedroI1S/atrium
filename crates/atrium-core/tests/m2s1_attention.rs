//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Attention: `InboxReason::ChecksFailed`.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-08's, which
//! un-ignores each one as it implements it (contract §8).

/// M2S1-08.
#[test]
#[ignore = "M2S1-08"]
fn checks_failed_ranks_below_cleanup_unverified() {
    unimplemented!("M2S1-08")
}

/// M2S1-08: `attention_detail` carries "Checks failed: <names>".
#[test]
#[ignore = "M2S1-08"]
fn checks_failed_keeps_attention_fields() {
    unimplemented!("M2S1-08")
}

/// M2S1-08.
#[test]
#[ignore = "M2S1-08"]
fn notify_checks_failed_is_honoured() {
    unimplemented!("M2S1-08")
}
