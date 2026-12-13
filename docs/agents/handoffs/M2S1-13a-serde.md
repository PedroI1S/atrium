# M2S1-13a-serde handoff

Branch `agent/sonnet/M2S1-13a-serde`. One change request open (CR-28); everything else is done.

## Done
- **`examples/export-ts.rs`** registers every type of `workspace`, `git`, `checks` and `terminal`, plus `LocationRequest` and `StopMode`. `bindings/protocol.ts` was regenerated (134 added lines, no removals). It now has the types no command or message names directly: `ConfigFile`, `StreamOpened`, `CheckRunList`, `CommitInfo`, `DiffSummary`, `FileDiff`, `PushPreview`, `MergePreview`, `RunConfig`, `CheckDef` and the diff pieces. `scripts/check-protocol-ts` passes, and `pnpm typecheck` in `app/` passes.
- **`tests/m2s1_serde.rs`**, all four stubs implemented and un-ignored, none renamed or weakened:
  - `every_new_type_has_a_serde_shape`: the JSON of every type in `workspace.rs`, `git.rs`, `checks.rs` and `terminal.rs` (each enum variant, `Option` fields as `null`, `RunConfig.env` as pairs), `Location`, `InboxReason::ChecksFailed` and its ranking, `RuleScope::Workspace`, `RememberScope::Workspace`, `ThreadSummary.checks_failed` (omitted when `None`), `LocationRequest`, `StopMode`, `Hello.replace`, `SubscribeWorkspaces`, all 33 new `DaemonCommand` variants (also wrapped in `ClientMessage::Command`), all 12 new `ServerMessage` variants, and the 8 new `ErrorCode`s.
  - `start_thread_without_location_is_home`: M1 JSON without `location` gives `Home`, `Home` is left out on output, a non-Home location round-trips, and an explicit `home` parses.
  - `hello_without_replace`: M1 JSON without `replace` gives `None` and is left out on output, `null` parses, both `StopMode`s round-trip, and `Incompatible` keeps its shape.
  - `s14_largest_instances_fit_max_response_bytes`: builds the largest legal instance of every new message and response type with six-byte escaping (a control character in every string), each at its cap, and asserts it is at most `MAX_RESPONSE_BYTES` and still round-trips. `DiffSummary` and `FileDiff` are built up to their own serialized cuts.
- One new test, `s14_check_run_list_fits_max_response_bytes`, is **ignored with `CR-28`** (see below).

## Not done
- **CR-28** (`docs/agents/change-requests.md`): the largest legal `CheckRunList` (56 runs, 33 results each, 4096-byte error messages) is 47,875,729 bytes serialized, 5.7 times `MAX_RESPONSE_BYTES`, so S14's test can't pass as the contract is written. Proposed fix: a 256-byte cap on `CheckStatus::Error.message` and `RunOutcome::Error.message` (list then about 3.9 MB). The test is written and ignored; un-ignore it once CR-28 is decided and the limit is in `limits.rs`. This is the only ignored test, and it is the one deviation from "none may remain ignored".
- I did not check the §4 promises' tests outside S14 (none else belongs to these owned paths).

## Verification (run in the foreground, `CARGO_TARGET_DIR=/home/rodrigo/.t-m2s1-13a-target-dir`)
- `cargo clippy -p atrium-protocol --all-targets --features ts -- -D warnings`: clean.
- `cargo test -p atrium-protocol --all-targets --features ts`: unit 1 passed; `m2s1_serde` 4 passed, 1 ignored (CR-28); `serde_shape` 14 passed; total 19 passed, 0 failed, 1 ignored.
- `scripts/check-protocol-ts`: up to date. `pnpm typecheck` (`app/`): pass.
- Re-run with `--ignored` to see CR-28's failure: `cargo test -p atrium-protocol --test m2s1_serde -- --ignored`.

## Gotchas
- `s14_largest_instances_fit_max_response_bytes` takes about 11 s in a debug build (it serializes and parses tens of megabytes).
- I appended CR-28 to `change-requests.md` with a shell heredoc (documentation text, no test data); everything else was written with the file tools.
