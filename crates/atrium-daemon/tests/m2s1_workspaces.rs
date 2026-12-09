//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: workspaces, roots, config trust, SubscribeWorkspaces.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 1: absolute, canonical, a main worktree, git >= 2.39, not `/`, `~` or Atrium's folders, not already in a live workspace.
#[test]
#[ignore = "M2S1-07a"]
fn req1_root_validation() {
    unimplemented!("M2S1-07a")
}

/// S2.
#[test]
#[ignore = "M2S1-07a"]
fn s2_linked_worktree_config_never_runs() {
    unimplemented!("M2S1-07a")
}

/// S2.
#[test]
#[ignore = "M2S1-07a"]
fn s2_edited_config_runs_nothing_until_trusted() {
    unimplemented!("M2S1-07a")
}

/// S2.
#[test]
#[ignore = "M2S1-07a"]
fn s2_retrusted_file_rejects_queued_run() {
    unimplemented!("M2S1-07a")
}

/// S2.
#[test]
#[ignore = "M2S1-07a"]
fn s2_automatic_runs_need_auto_checks_turn_and_completed_turn() {
    unimplemented!("M2S1-07a")
}

/// S2: Precondition, Untrusted, Invalid.
#[test]
#[ignore = "M2S1-07a"]
fn s2_run_checks_errors() {
    unimplemented!("M2S1-07a")
}

/// §3.1 [D-013].
#[test]
#[ignore = "M2S1-07a"]
fn default_preset_refuses_home_and_full_access() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_remove_workspace_refused_while_active_or_blocked() {
    unimplemented!("M2S1-07a")
}

/// S14.
#[test]
#[ignore = "M2S1-07a"]
fn s14_get_config_returns_the_complete_file_and_its_hash() {
    unimplemented!("M2S1-07a")
}

/// §3.7: `ConfigState::TooLarge` past `ATRIUM_TOML_MAX_BYTES`; non-UTF-8 bytes give a `ConfigError` before `parse`.
#[test]
#[ignore = "M2S1-07a"]
fn config_over_max_bytes_or_non_utf8_is_refused_at_load() {
    unimplemented!("M2S1-07a")
}

/// §3.4: one item per message, then `WorkspacesSynced`, nothing lost or reordered.
#[test]
#[ignore = "M2S1-07a"]
fn subscribe_workspaces_snapshot_then_synced() {
    unimplemented!("M2S1-07a")
}
