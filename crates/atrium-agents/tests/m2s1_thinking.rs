//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md` §3.4 and §8,
//! M2S1-17; CR-27): thinking from both adapters.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-17's, which
//! un-ignores each one as it implements it (contract §8).

/// M2S1-17 requirement 1: an unknown or older CLI starts without `--thinking-display`.
#[test]
#[ignore = "M2S1-17"]
fn claude_flag_only_for_a_cli_that_accepts_it() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 1, 3: summarized thinking streams as `Reasoning` with `elapsed_ms`.
#[test]
#[ignore = "M2S1-17"]
fn claude_thinking_text_and_time() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3: one empty `Inline` completion, no delta.
#[test]
#[ignore = "M2S1-17"]
fn claude_thinking_without_text_is_time_only() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 2.
#[test]
#[ignore = "M2S1-17"]
fn codex_sends_summary_auto_unless_the_user_set_one() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 2, 3.
#[test]
#[ignore = "M2S1-17"]
fn codex_reasoning_text_and_time() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3.
#[test]
#[ignore = "M2S1-17"]
fn codex_reasoning_without_text_is_time_only() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3.
#[test]
#[ignore = "M2S1-17"]
fn a_stopped_turn_completes_open_reasoning_with_its_time() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 (contract §3.4).
#[test]
#[ignore = "M2S1-17"]
fn reasoning_with_neither_text_nor_time_is_never_emitted() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3.
#[test]
#[ignore = "M2S1-17"]
fn interleaved_blocks_are_timed_separately() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3: `None`, never 0.
#[test]
#[ignore = "M2S1-17"]
fn a_completion_without_a_start_has_no_time() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3.
#[test]
#[ignore = "M2S1-17"]
fn a_session_that_ends_mid_block_closes_it_with_its_time() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3.
#[test]
#[ignore = "M2S1-17"]
fn a_new_incarnation_starts_with_no_open_block() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 3: times come from the recording, not a clock.
#[test]
#[ignore = "M2S1-17"]
fn two_replays_of_a_recording_give_identical_events() {
    unimplemented!("M2S1-17")
}

/// M2S1-17 requirement 5: scrubbed as M1's; a synthetic one is named as such.
#[test]
#[ignore = "M2S1-17"]
fn live_fixtures_with_and_without_text_for_both_agents() {
    unimplemented!("M2S1-17")
}
