# issue120-close-during-build review, round 2 (Neon)

## Verdict

**approve**

All three findings from round 1 are fixed cleanly in `1899636b` and documented in `b2db9b64`, with no new defects introduced.

## Findings

None.

## Already on dev

None beyond the two items noted in round 1 (now tracked as #129 for the missing drop guard in `s10_close_is_verified_during_a_build` and #128 for the S10 contract text in [m2-stage1.md](../../../docs/contracts/m2-stage1.md#L760-L762)).

## Checked and fine

- **Round 1, finding 1 (deadline checks):** [session_of_group](../../../crates/atrium-host/src/pty.rs#L2191-L2236) now checks `until.check()?` before all 7 kernel calls (and skips `other == pid` before asking for `unique_id(other)`), and [System::was_listed](../../../crates/atrium-host/src/pty.rs#L2281-L2293) checks `self.until.check()?` before both `born` and `id`. Soundness is preserved. The new shared unit test [nothing_is_asked_after_time_ran_out](../../../crates/atrium-host/src/pty.rs#L3823-L3869) exercises all 7 `Question` variants, verifies no follow-up query runs after time expires in any question, covers all 9 new checks, and resets thread-local `AHEAD` on drop.
- **Round 1, finding 2 (`this_kernel_answers_as_its_source_says`):** [pty.rs](../../../crates/atrium-host/src/pty.rs#L4058-L4121) now passes `NO_SESSION = u32::MAX` (cannot collide with any PID/SID on wraparound) and retries `xnu.list(later())` with a 1 ms sleep up to 60 s until `listing.whole` is true.
- **Round 1, finding 3 (doc comments):** The module doc ([pty.rs](../../../crates/atrium-host/src/pty.rs#L91-L99)), `Pty::close` ([pty.rs](../../../crates/atrium-host/src/pty.rs#L338-L347)), and `look_at_all` ([pty.rs](../../../crates/atrium-host/src/pty.rs#L1929-L1944)) consistently describe both known macOS limits (including parent-initiated `setpgid`), name all conditions that can exhaust the timeout on macOS (heavy load, constant `setsid`, another user's processes, Rosetta), and stay concise.
- **Linux `-D warnings` & shared tests:** Every symbol added in the rework (`Question::List`, `Question::MembersOfGroup`, `Table::last`, `Table::note`, and `nothing_is_asked_after_time_ran_out`) is used in shared tests on Linux; macOS-only changes remain behind `#[cfg(target_os = "macos")]`. Non-test Linux code is unchanged.
- **Scope & handoff:** Worker commits touch only the brief's owned paths ([pty.rs](../../../crates/atrium-host/src/pty.rs), [m2s1_pty.rs](../../../crates/atrium-host/tests/m2s1_pty.rs), [issue120-close-during-build.md](../../../docs/agents/handoffs/issue120-close-during-build.md)), and the handoff's commit hashes and counts (9 checks, 24 `pty::` tests and 25 `m2s1_pty` tests on macOS) match the code.
