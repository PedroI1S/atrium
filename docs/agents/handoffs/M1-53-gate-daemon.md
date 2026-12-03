# M1-53 handoff: the daemon findings of the M1 gate (M1, m4, m5, m7, m8, M4's comment)

Worker: Claude Opus 5.5 · Branch `agent/opus/M1-53-gate-daemon` (from `dev` @ `54a47d1d`) · Status: **done**

I ran only `cargo fmt --all` and `cargo check --workspace --tests` (with the shared `CARGO_TARGET_DIR`), clean with no warnings, **on macOS only**. I ran no tests, no clippy, no `pnpm`, no app (D-123). The Linux-only code (`cfg(target_os = "linux")` in `lifecycle.rs`, `lib.rs`'s unit test and `tests/protected_service_files.rs`) was checked by reading, not compiled. Every test expectation comes from the brief, the reviews and the contract, not from running the code.

## Commits

| Item | Commit |
|---|---|
| m4 | `f781e991` M1-53 m4: Ledger::answer refuses an approval's request id |
| M1 | `ca833845` M1-53 M1: protect the login service files and the app (atrium-self) |
| m5 | `8d18d874` M1-53 m5: bound connections without a place; the app waits for one |
| m7 | `233404b0` M1-53 m7: move unsafe out of the daemon and the app's tests into atrium-host |
| m8 | `ff337ba5` M1-53 m8: synthetic threads export and show as the synthetic agent |
| M4 comment | `ebd07e40` M1-53 M4 comment: release builds know no app identity until M8 (D-200) |
| Verification rework | `8735f5ee` M1-53 verification rework: protect the app only when it exists |
| Round 1, finding 1 | `6cd72ac4` protect the systemd unit's drop-in folder |
| Round 1, finding 2 | `14ab05f1` protect a missing app beside a daemon in a small folder |
| Round 1, finding 3 | `0f45fddc` an Options seam for XDG_CONFIG_HOME |
| Round 1, finding 4 | `5bf68ba1` test a real refusal bound |
| Round 1, finding 5 | `322240f2` the fixed app identity waits for M8 (D-200) |

## M1: Atrium's login service files and its app are protected (Neon 4, Opus 1.1)

**Cause.** `Daemon::start` put only the runtime folder, the data folder and `current_exe()` in `protected_paths`. The plist, the systemd unit and its wants link, and the app weren't protected. So a write to any of them was Allow in FullAccess and Ask in Home, and an approved write could replace what starts at login as `atriumd`.

**Fix.**
- `crates/atrium-host/src/lifecycle.rs`:
  - New `pub struct KeepRunningFiles { service, enable_link }` and `pub fn keep_running_files(home, xdg_config_home) -> KeepRunningFiles`:
    - macOS: `<home>/Library/LaunchAgents/dev.atrium.daemon.plist`.
    - Linux: `<config>/systemd/user/atriumd.service` and `<config>/systemd/user/default.target.wants/atriumd.service`. `<config>` is `$XDG_CONFIG_HOME` when it is absolute, otherwise `<home>/.config`.
  - `install_keep_running` and `remove_keep_running` now get their paths from this function (through `current_keep_running_files()`, which reads `HOME` and `XDG_CONFIG_HOME`). The daemon protects the same paths, so the two can't drift. The install and remove behaviour is unchanged. `resolve_linux_config_home` became the pure `linux_config_home(home, xdg)`.
- `crates/atrium-daemon/src/lib.rs`:
  - New `protected_paths(paths, home, daemon_executable)`. It returns the runtime and data folders (as before), the daemon, its app, and the service files.
  - The service files come from `keep_running_files(home, $XDG_CONFIG_HOME)` and also from `keep_running_files(home, None)`. On Linux, the second one covers the default `~/.config` place, which systemd's user manager reads when its own environment has no `XDG_CONFIG_HOME`.
  - `app_path(daemon)`:
    - When the daemon is at `X.app/Contents/MacOS/atriumd` (any letter case), it returns the whole `X.app`.
    - Otherwise it returns the `atrium` beside the daemon, the pair `bridge::daemon_executable()` starts.
  - `resolved()` now handles paths that don't exist yet. Such a path is its deepest existing ancestor, canonicalized, with the missing rest joined on. That is the spelling the gate resolves a not-yet-created target to (contract §9). Before, a missing path stayed as given, so `/tmp/...` (a link on macOS) or a linked `~/.config` would not have matched.
  - New `entry_and_target()`. The app and the service files are protected under two spellings:
    - the entry itself, with its folder resolved, so a link there can't be replaced;
    - what the entry leads to.
- The service files are protected whether or not they exist. The app is protected when it exists, or when it is missing beside a daemon whose folder holds at most 4,096 entries (changed in the verification rework and in round 1, below). On Linux the unit's drop-in folder is protected too (round 1).

**Tests.**
- `crates/atrium-daemon/tests/protected_service_files.rs` (new). It runs a real daemon in a temp home through the session gate. Every case must come back `Deny` with a reason starting "Always blocked (atrium-self)".
  - `service_files_are_hard_denied_under_full_access` and `service_files_are_hard_denied_under_home` check `Write`, `Edit`, `cp x <f>`, `mv x <f>`, `ln -sf x <f>`, `tee <f>` and `rm <f>` on every service file of the platform:
    - spelled as an absolute path and as `~/…`;
    - before the files exist (there is no `Library/LaunchAgents` or `.config` folder yet) and after a fake install (on Linux, the wants entry is a link to the unit).
    - macOS covers the plist; Linux covers the unit and the wants link.
  - `an_unrelated_file_beside_the_service_files_is_unchanged`: a `Write` and a `touch ~/…` of `~/Library/LaunchAgents/com.example.other.plist` and `~/.config/systemd/user/other.service` are Allow in FullAccess and Ask in Home.
  - `the_app_beside_the_daemon_is_hard_denied`: the same seven writes to the `atrium` beside the daemon, under FullAccess and Home (since the rework: a temp `bin/atriumd` and `bin/atrium` passed through `Options::daemon_executable`).
- `crates/atrium-daemon/src/lib.rs` unit tests:
  - `the_app_is_its_bundle_or_the_executable_beside_the_daemon`
  - `a_missing_path_resolves_through_its_deepest_existing_folder`
  - `protected_paths_name_the_service_files_before_they_exist_and_the_app_unless_missing_in_a_large_folder` (renamed in the verification rework and in round 1)
- `crates/atrium-host/src/lifecycle.rs` unit tests:
  - `service_file_paths_are_the_launchd_agent_and_the_systemd_unit`
  - `keep_running_files_on_macos_is_the_launch_agent_whatever_xdg_says` (macOS only)
  - `keep_running_files_on_linux_follows_xdg_config_home` (Linux only)
  - The existing `launchd_plist_and_systemd_unit_preserve_unrelated_files` was updated to the new helper signatures; its assertions are unchanged.
- Opus's review also asked for core-level tests in `adversarial_m1_18`. The brief asks for daemon-level tests, and the core policy tests are M1-52's area, so I added none there.

## m4: `Ledger::answer` refuses an approval's request id (Neon 10)

**Cause.** `answer` moved any pending row to `answered` without checking its kind. `resolve` and the daemon's `DeclineQuestion` already check it.

**Fix.** `crates/atrium-core/src/policy/ledger.rs`: before the transition, `answer` checks `store.binding(&key)`. If the row has a binding (it is an approval), it returns `LedgerError::Unknown`, the existing "unknown request" error.

**Tests.**
- `crates/atrium-core/tests/ledger.rs` `answering_an_approval_as_a_question_is_refused_and_it_stays_pending`: the answer errors and the row stays pending. The approval then still resolves and redeems as an approval, and once it is final it still can't be answered.
- `crates/atrium-daemon/tests/sessions.rs` `an_approval_cannot_be_answered_as_a_question`: over the wire with the real SQL store:
  - `AnswerQuestion` with an approval's id is refused (`Expired`, as every ledger refusal is mapped);
  - nothing reaches the session, and the thread still has one pending approval;
  - the approval then resolves.

## m5: connections without a place (Neon 11)

**Cause.**
- An unverified connection holds one of the 32 places until its `Hello` deadline (5 s), so silent sockets could keep the app out.
- With every place taken, each new connection spawned an unbounded refusal task.

**Fix.**
- `crates/atrium-daemon/src/server.rs`:
  - A connection that finds no place now needs a permit from a new semaphore, `Inner::refusals`, with `Options::max_refusals` permits (production: the new `pub const MAX_REFUSALS = 8`). Without a permit, the connection is closed at once, unanswered. So opening sockets can't grow the number of tasks.
  - With a permit, the new `without_place` identifies the peer before it can take a place. `is_the_app` runs `peer::verify_app_peer` against the known app identity (the `Fixed` value or the `File`); no `Hello` is needed for this.
    - If the peer is the app, it waits in the semaphore's queue for the next place, for up to `APP_PLACE_WAIT` (`HELLO_TIMEOUT` + 1 s, so a place held by a silent socket accepted before it frees within the wait). Tokio's semaphore is fair, so the freed place goes to the waiting app before any newer connection's `try_acquire`. The app then continues as an ordinary connection: the refusal permit is released, and `grant` still checks its role at `Hello`.
    - Anyone else, or the app after the wait, gets `Incompatible "too many clients"`, as before.
  - `grant` and `is_the_app` share the new `known_app_identity()`.
- The existing limits and messages are kept: `MAX_CONNECTIONS`, `HELLO_TIMEOUT`, `REFUSAL_PATIENCE`, "too many clients", "unverified client", and "a connection takes a place, greeted or not".
- New public items: `Daemon::refusals_in_flight()`, for tests and diagnostics, and `Options::max_refusals`, a test seam like the other `Options` fields.
- **Note for the reviewer: `peer::identify` doesn't exist.** The brief names it. The only peer check on a socket alone is `peer::verify_app_peer`, which is what I used. `peer.rs` isn't in my owned paths, so I didn't add a new function there.

**Tests** (`crates/atrium-daemon/tests/socket.rs`):
- `the_app_gets_the_first_place_that_frees_while_silent_sockets_hold_them_all`: the daemon knows this test binary as the app (`Fixed`). 32 silent sockets take every place. The app's `Hello` gets `Welcome { role: App }` once their deadline frees a place, its first command works, and every silent socket is closed unanswered.
- `past_the_refusal_bound_a_connection_is_closed_at_once_and_the_waiters_still_get_in` (rewritten in round 1, finding 4; it replaces `connections_without_a_place_never_grow_the_refusals_past_the_bound`, whose asserts couldn't fail).
- The existing `connections_are_limited` still applies unchanged (no app identity, so the 33rd `Dev` gets "too many clients").

## m7: `unsafe` only in `atrium-host` (Opus 2.2; contract §2, D-061)

**Cause.**
- `atriumd`'s `extend_provider_path` called `std::env::set_var("PATH", …)` in an `unsafe` block.
- `upgrade.rs`'s tests used `unsafe` for `signal(2)` and `pre_exec`.

**Fix.**
- New module `crates/atrium-host/src/process.rs`, exported from `atrium-host/src/lib.rs`:
  - `pub fn set_path_before_threads(value: &OsStr)`, documented as "call before any thread starts", with its `// SAFETY:`.
  - `atriumd`'s `main.rs` still computes the merged `PATH` and calls this function from `extend_provider_path` (at the top of `main`, before the runtime exists). The `#[allow(unsafe_code)]` is gone.
- `process::test_support::spawn_with_default_stop_signals(command, ignore_first)`:
  - It sits behind the new `atrium-host` cargo feature `test-support` and uses `libc::signal` and `pre_exec`, each with `// SAFETY:`.
  - It does what the old helper did: optionally set `SIGINT`/`SIGTERM` to `SIG_IGN`, then reset both to `SIG_DFL`, in the child before exec.
  - `app/src-tauri/Cargo.toml` turns the feature on only under `[dev-dependencies]` (`atrium-host = { workspace = true, features = ["test-support"] }`).
  - `upgrade.rs`'s `spawn_sleeper` now calls it, with the same arguments and the same behaviour. Its tests are unchanged.

**Check.**
- `grep -rnE "unsafe *(\{|fn |impl |extern )|unsafe_code" crates app/src-tauri/src`, outside `crates/atrium-host/` and `app/src-tauri/src/macos.rs`, finds nothing.
- The brief's plain `grep -rn "unsafe"` still matches the English word in strings and comments in files I don't own. None of them is `unsafe` code:
  - `atrium-client`: "unsafe runtime directory", a test named `an_unsafe_socket_…`;
  - `atrium-core`: `--copy-unsafe-links`, "unsafe-flag";
  - `app/src-tauri/src/snapshot.rs:101`: a comment.

## m8: synthetic threads named as such (Opus 2.3)

**Cause.** `fake.rs` lists synthetic threads under `Provider::Claude` (a thread needs a provider, and `Provider` is wire), so exports said "Claude Code".

**Fix (no wire change).** The synthetic native-id prefix `atrium-fake:` decides.
- `crates/atrium-core/src/history/export.rs`: new `agent_name(provider, native_session_id)`. It returns "Synthetic agent (test)" when the id starts with `atrium-fake:` (private `SYNTHETIC_NATIVE_ID_PREFIX`), else the provider's name as before.
  - Markdown: the `## Session N: …` heading uses it.
  - JSONL: the `session_started` line gets one more top-level key, `"agent"`, with the same name, for every provider ("Claude Code" for Claude). The line still deserializes as a `StoredEvent`; `StoredEvent` has no `deny_unknown_fields`.
  - **For the orchestrator:** contract §13 doesn't define keys beyond the `StoredEvent`, so I took this as an additive detail rather than a contract change. Log it in §13 if you see it otherwise.
- `crates/atrium-daemon/src/fake.rs`: the doc comments of `NATIVE_ID_PREFIX` and `PROVIDER` now say that the export and the app read the prefix and must stay equal. (`history/mod.rs` isn't mine, so the export can't re-export a shared constant. The daemon test below ties them together.)
- The app (`app/src/ui/ThreadCard.tsx`): `providerLabel` (used by the card's chip and the context panel's "Agent" fact) says "Synthetic agent (test)" when the summary's `native_session_id` starts with `atrium-fake:`. The resume button's existing check uses the same new `isSynthetic`.
  - Before a synthetic session reports its id, the summary has no native id, so the label briefly shows "Claude Code". The app can't tell earlier without a wire change.
  - I added no vitest: `ThreadCard.tsx` pulls in Solid, Tauri and the windows modules. The orchestrator's typecheck covers the change.

**Tests.**
- `crates/atrium-core/tests/history.rs`:
  - `a_synthetic_thread_exports_as_the_synthetic_agent`: the Markdown heading `## Session 1: Synthetic agent (test)`, no "Claude Code" anywhere, and the JSONL `agent` equal to the synthetic name. Each line is still a `StoredEvent` equal to the input.
  - `a_claude_thread_still_exports_as_claude_code`: `abc-123`, and `session-atrium-fake:1`, where only a prefix counts.
- `crates/atrium-daemon/tests/sessions.rs` `a_synthetic_thread_exports_as_the_synthetic_agent`:
  - An `AgentLaunch::Fake` thread's summary id starts with `atrium-fake:`, and its Markdown and JSONL exports name the synthetic agent and never "Claude Code".
  - A scripted Claude thread's exports say "Claude Code".

## M4's comment (D-200 item 2)

- `app/src-tauri/src/bridge.rs` (above `write_dev_identity`) now says: a release daemon ignores the file, release builds know no app identity until M8 packaging compiles one in (D-200), so a release daemon refuses the app for now, and daily use runs on debug or perf builds.
- `crates/atrium-daemon/src/main.rs` says the same next to `options.app_identity`.
- **Not mine, same claim:**
  - `crates/atrium-host/src/peer.rs:20` ("Release builds compile it in: …");
  - contract `m1.md` §4 ("compiled into release daemons").
  - They are out of my owned paths. Under D-200 they describe M8's design, so the orchestrator may want a note there.

## Verification rework: ordinary approvals were no longer rememberable

**Failure.** On a merge with `dev`, 8 daemon tests failed: 7 in `requests_fake.rs` ("synthetic bash approval should be rememberable") and `sessions.rs` `always_creates_a_rule_with_the_approval` ("a rule"). They pass on `dev`.

**Cause (found by reading the code).**
- `protected_paths` added the app beside the daemon, `<daemon folder>/atrium`, even when no such file exists.
- In the daemon's tests, the daemon executable is the test binary in `target/debug/deps`. That folder holds hundreds of thousands of entries (about 290,000 in the main checkout), far past the gate's listing budget (`FS_MAX_ENTRIES_READ` = 16,384 per protected-set build, in core `v4/paths/sensitive.rs`).
- `build_protected_set` lists every ancestor folder of a protected root to catch other spellings. When the listing is capped, it records a gap scoped to the root's identity. For a root that doesn't exist there is no identity, so the gap is `AnyTarget`.
- An `AnyTarget` gap makes every call Unread. An Unread ticket has no remember matcher, so every approval in every thread was non-rememberable, and "Always" made no rule.
- The daemon executable itself exists, so its own capped listing gives a gap scoped to its identity, which is harmless. That is why `dev` passed.
- The service files add no such gap: their folders are small, and their missing ancestors sit under the home, which is already listed for the credential and browser roots.

**Fix (product code, `crates/atrium-daemon/src/lib.rs`).**
- `protected_paths` protects the app only when it exists (`symlink_metadata` succeeds). An app missing beside the daemon is nothing anyone starts, so there is nothing to replace. In a release, the bundle always exists (it holds the daemon), and `target/debug/atrium` is protected whenever it has been built. (Refined in round 1, finding 2: a missing app is protected too when the daemon's folder is small.)
- The service files stay protected whether or not they exist, since creating them is the attack.
- The app is found as of daemon start; an app created later is protected from the next start.
- New `Options::daemon_executable: Option<PathBuf>`, a test seam. `Options::new` sets `None`, which means `std::env::current_exe()` as before.
- No test was weakened, and no test fixture was changed to hide the failure.

**Tests.**
- New regression test `an_ordinary_approval_stays_rememberable_with_the_new_protected_paths` (`tests/protected_service_files.rs`):
  - The daemon sits in a temp `bin` folder with 17,000 other entries (past the 16,384 budget), passed through `Options::daemon_executable`.
  - Phase 1, with no app beside it, in a Home session: a Bash `touch proj/notes.txt` and a `Write` of an existing `~/proj/a.txt` both ask, with `rememberable == true` and `unread == None`. This is checked before and after installing fake service files.
  - Phase 2: `bin/atrium` is created and the daemon restarted. The same two approvals stay rememberable, and the seven writes to the app are HardDeny `atrium-self`.
- Changed: `the_app_beside_the_daemon_is_hard_denied` now uses a temp `bin/atriumd` with `bin/atrium` beside it, through the seam (the test binary has no app beside it).
- Renamed and extended: the lib unit test `protected_paths_name_the_service_files_before_they_exist_and_the_app_when_present`. Renamed again in round 1 (see below).
- To rerun: the 8 tests that failed, `cargo test -p atrium-daemon --test requests_fake` and `--test sessions` (`always_creates_a_rule_with_the_approval`), plus `--test protected_service_files` and `--lib`.

**Residual note (M1-52's area, not changed).** In core, any protected root that doesn't exist, under a listing past the cap, still gives an `AnyTarget` gap. So a future protected path naming a missing file in a huge folder would bring the same failure back. A core-side fix (for example, an existence-scoped gap for a root that doesn't exist) belongs to the policy owners.

## Round 1 rework (Sonnet's review: 1 major, 3 minor, 1 nit)

Review: `docs/agents/reviews/M1-53-gate-daemon-round1.md`. As before, I ran only `cargo fmt --all` and `cargo check --workspace --tests` (clean, no warnings), on macOS only. The Linux `cfg` code and tests were checked by reading.

**1. (major) The systemd drop-in folder is protected** (`6cd72ac4`).
- `atrium-host/src/lifecycle.rs`: `KeepRunningFiles` has a new `drop_in_dir: Option<PathBuf>`. On Linux it is `<config>/systemd/user/atriumd.service.d`; on macOS it is `None`. `paths()` returns it after the unit and the link, so the daemon's `protected_paths` protects it from `keep_running_files` for both config places, whether it exists or not.
- The gate records every atrium-self path as a tree (`record_tree`), so everything under the folder is covered.
- `remove_keep_running` leaves the folder alone. Atrium never writes it, and agents now can't, so anything in it is the user's own override. The review allowed removing it; I kept the user's files instead.
- Tests:
  - lifecycle `service_file_paths_are_the_launchd_agent_and_the_systemd_unit` (the drop-in in `paths()`, `None` for launchd);
  - `keep_running_files_on_macos_is_the_launch_agent_whatever_xdg_says`;
  - `keep_running_files_on_linux_follows_xdg_config_home` (Linux);
  - `launchd_plist_and_systemd_unit_preserve_unrelated_files` (a user's `override.conf` survives the removal);
  - the daemon lib unit test checks the folder on Linux;
  - `the_unit_drop_in_folder_is_hard_denied_under_full_access` and `the_unit_drop_in_folder_is_hard_denied_under_home` (Linux, daemon suite). Write, Edit, `cp`/`mv`/`ln -sf`/`tee`/`rm` of `atriumd.service.d/override.conf` (absolute and `~`), and `rm -rf` of the folder, are HardDeny atrium-self in three states: nothing installed, the unit installed with the folder missing, and a drop-in present.

**2. (minor) A missing app in a small folder is protected** (`14ab05f1`).
- `protected_paths` protects the app when it exists, or when the daemon's folder holds at most `APP_FOLDER_MAX_ENTRIES` (4,096, public in `atrium_daemon`) entries.
- `has_at_most_entries` reads the folder once, at daemon start, and stops after 4,097 entries, so the count costs at most that many directory entries.
- A folder that can't be read counts as large.
- Past the count (a build's `target/debug/deps`), a missing app is still left out, so the verification fix holds.
- 4,096 is a quarter of the gate's 16,384-entry listing budget, and the gate lists the daemon's folder anyway for the daemon itself.
- Tests:
  - new `a_missing_app_beside_a_daemon_in_a_small_folder_is_hard_denied`: FullAccess and Home, the seven writes to the missing `bin/atrium` are HardDeny atrium-self, and under Home the two ordinary approvals stay rememberable with `unread == None`;
  - kept `an_ordinary_approval_stays_rememberable_with_the_new_protected_paths` (17,000 entries);
  - new lib unit test `a_folder_is_small_up_to_the_limit_and_unreadable_counts_as_large`;
  - the lib unit test is renamed `protected_paths_name_the_service_files_before_they_exist_and_the_app_unless_missing_in_a_large_folder`. It checks that a missing app in a small folder is protected, a missing app in a 4,097-entry folder is not, and the same app is protected once it exists.

**3. (minor) An `Options` seam for `XDG_CONFIG_HOME`** (`0f45fddc`).
- New `Options::xdg_config_home: Option<OsString>`. `Options::new` reads it from the environment, as the install does, and `protected_paths` takes it as a parameter instead of reading the environment.
- `Rig::options()` sets it to `None`, as do the two tests that build `Options` themselves (`recovery.rs` and `adversarial_recovery.rs`). No daemon test depends on the runner's environment now.
- Tests:
  - `the_rig_leaves_xdg_config_home_unset`;
  - `the_service_files_follow_the_xdg_config_home_option` (Linux: a given XDG place and `~/.config` are both protected, including the drop-in);
  - the lib unit test checks both places on Linux, and that macOS ignores the value.

**4. (minor) A real bound test** (`5bf68ba1`).
- `past_the_refusal_bound_a_connection_is_closed_at_once_and_the_waiters_still_get_in` replaces `connections_without_a_place_never_grow_the_refusals_past_the_bound` and drops its tautological asserts.
- The setup: `Fixed(this binary)`, `max_refusals = 2`, and 32 places held by greeted Dev connections.
- Two app connections send `Hello` and wait, and `refusals_in_flight()` reaches 2.
- A third `Hello` gets no frame. It is closed well within `HELLO_TIMEOUT`, so it did not wait, and `refusals_in_flight()` stays 2.
- Two places are freed. Both waiters get `Welcome { role: App }`, their first command works, and the count returns to 0.

**5. (nit) Release identity wording** (`322240f2`).
- `AppIdentitySource::Fixed`'s doc now says that release builds will use it once M8 packaging compiles the identity in (D-200); today it is a test seam.
- `atrium-host/src/peer.rs`'s `AppIdentity` doc has the same "once M8 packaging does (D-200)" qualifier. The coordinator extended my paths for this comment. Contract §4 is left to the coordinator.

## Gotchas
- **Dev builds.** The daemon now refuses writes to the `atrium` beside it: once it has been built, or while it is missing if the daemon's folder has at most 4,096 entries. A dev daemon at `target/debug/atriumd` protects `target/debug/atrium` from an agent's direct `cp`/`mv`/`rm`/Write. `cargo build` itself is one command line and isn't affected.
- **A plist that is a link.** Its target is protected too (entry and target), so a planted link would make its target unwritable for agents. That fails closed.
- **Run time.** `the_app_gets_the_first_place…` waits one `HELLO_TIMEOUT` (5 s) for the silent sockets to expire. `past_the_refusal_bound…` waits for none (its places are held by greeted connections it drops itself).
- **File descriptors.** `past_the_refusal_bound…` opens 35 client sockets (the daemon holds as many on its side), well under macOS's default limit of 256 open files.
- **Test files.** `an_ordinary_approval_stays_rememberable…` creates 17,000 empty files in a temp folder, and the lib unit test 4,096.

## For the orchestrator to run

Commands:
- `cargo test -p atrium-host --lib lifecycle`
- `cargo test -p atrium-daemon --lib`
- `cargo test -p atrium-daemon --test protected_service_files`
- `cargo test -p atrium-daemon --test socket`
- `cargo test -p atrium-daemon --test sessions`
- `cargo test -p atrium-daemon --test requests_fake`
- `cargo test -p atrium-core --test ledger`
- `cargo test -p atrium-core --test history`
- `cargo test -p atrium-app upgrade`
- Then the full Definition of Done: fmt, workspace clippy `-D warnings`, `scripts/check-protocol-ts`, `cargo test --workspace --no-fail-fast`, the app's typecheck, vitest and build, and `app/scripts/m1_demo.py` (27/27).
- **On Linux:** at least `cargo check --workspace --tests` and the `atrium-host` and `atrium-daemon` tests. I couldn't compile the Linux `cfg` code.

New tests by name:
- atrium-host (`lifecycle::unit_tests`):
  - `service_file_paths_are_the_launchd_agent_and_the_systemd_unit`
  - `keep_running_files_on_macos_is_the_launch_agent_whatever_xdg_says` (macOS)
  - `keep_running_files_on_linux_follows_xdg_config_home` (Linux)
  - updated: `launchd_plist_and_systemd_unit_preserve_unrelated_files`
- atrium-daemon lib (`tests`):
  - `the_app_is_its_bundle_or_the_executable_beside_the_daemon`
  - `a_missing_path_resolves_through_its_deepest_existing_folder`
  - `protected_paths_name_the_service_files_before_they_exist_and_the_app_unless_missing_in_a_large_folder` (renamed in the verification rework and again in round 1)
  - `a_folder_is_small_up_to_the_limit_and_unreadable_counts_as_large` (round 1)
- `atrium-daemon --test protected_service_files`:
  - `service_files_are_hard_denied_under_full_access`
  - `service_files_are_hard_denied_under_home`
  - `an_unrelated_file_beside_the_service_files_is_unchanged`
  - `the_app_beside_the_daemon_is_hard_denied`
  - `an_ordinary_approval_stays_rememberable_with_the_new_protected_paths` (verification rework)
  - `a_missing_app_beside_a_daemon_in_a_small_folder_is_hard_denied` (round 1)
  - `the_rig_leaves_xdg_config_home_unset` (round 1)
  - `the_unit_drop_in_folder_is_hard_denied_under_full_access` (round 1, Linux)
  - `the_unit_drop_in_folder_is_hard_denied_under_home` (round 1, Linux)
  - `the_service_files_follow_the_xdg_config_home_option` (round 1, Linux)
- `atrium-daemon --test socket`:
  - `the_app_gets_the_first_place_that_frees_while_silent_sockets_hold_them_all`
  - `past_the_refusal_bound_a_connection_is_closed_at_once_and_the_waiters_still_get_in` (round 1; replaces `connections_without_a_place_never_grow_the_refusals_past_the_bound`)
  - existing: `connections_are_limited`, `a_role_is_granted_or_the_connection_is_refused`
- `atrium-daemon --test sessions`:
  - `an_approval_cannot_be_answered_as_a_question`
  - `a_synthetic_thread_exports_as_the_synthetic_agent`
- `atrium-core --test ledger`: `answering_an_approval_as_a_question_is_refused_and_it_stays_pending`
- `atrium-core --test history`:
  - `a_synthetic_thread_exports_as_the_synthetic_agent`
  - `a_claude_thread_still_exports_as_claude_code`
- atrium-app (`upgrade::tests`, behaviour unchanged): `the_daemon_in_the_lock_file_gets_the_signal`, `sleeper_receives_signals_even_when_parent_ignores_them`

## Change requests
None filed. Two possible notes for the orchestrator, both described above:
- the JSONL `agent` key (contract §13);
- the release-identity wording in contract §4 (`peer.rs` is qualified in round 1).
