//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: streams, lanes, the handshake (S14, S15, S16).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07b's, which
//! un-ignores each one as it implements it (contract §8).

/// §3.4.
#[test]
#[ignore = "M2S1-07b"]
fn stream_frames_both_ways() {
    unimplemented!("M2S1-07b")
}

/// §3.4.
#[test]
#[ignore = "M2S1-07b"]
fn client_frame_on_check_stream_or_oversize_closes_connection() {
    unimplemented!("M2S1-07b")
}

/// §3.4.
#[test]
#[ignore = "M2S1-07b"]
fn frame_on_unknown_or_closed_stream_is_dropped() {
    unimplemented!("M2S1-07b")
}

/// S10: App (verified) and Dev connections open, attach to and write a terminal stream.
#[test]
#[ignore = "M2S1-07b"]
fn s10_app_and_dev_roles_attach_and_write() {
    unimplemented!("M2S1-07b")
}

/// S10: an `Agent { token }` connection is refused before any stream command (as in M1), and a stream command or frame from it never reaches a terminal.
#[test]
#[ignore = "M2S1-07b"]
fn s10_agent_role_cannot_attach_or_write() {
    unimplemented!("M2S1-07b")
}

/// S10: an App connection whose peer fails `verify_app_peer` never reaches the stream commands.
#[test]
#[ignore = "M2S1-07b"]
fn s10_unverified_app_cannot_attach_or_write() {
    unimplemented!("M2S1-07b")
}

/// S14: 4 control : 1 stream : 1 event, with a terminal and a replay running.
#[test]
#[ignore = "M2S1-07b"]
fn s14_lane_schedule_under_control_flood() {
    unimplemented!("M2S1-07b")
}

/// S14.
#[test]
#[ignore = "M2S1-07b"]
fn s14_control_updates_coalesced_per_id() {
    unimplemented!("M2S1-07b")
}

/// S15.
#[test]
#[ignore = "M2S1-07b"]
fn s15_finished_output_with_omitted_marker() {
    unimplemented!("M2S1-07b")
}

/// S15.
#[test]
#[ignore = "M2S1-07b"]
fn s15_live_output_from_the_attach_point() {
    unimplemented!("M2S1-07b")
}

/// S15.
#[test]
#[ignore = "M2S1-07b"]
fn s15_open_stream_survives_pruning() {
    unimplemented!("M2S1-07b")
}

/// S16: a daemon of another version stops itself on `replace` only from a verified App connection.
#[test]
#[ignore = "M2S1-07b"]
fn s16_hello_replace_stops_only_for_a_verified_app() {
    unimplemented!("M2S1-07b")
}
