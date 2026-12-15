# M2S1-06 review, round 1 (Neon)

Gemini 4 Neon `high` via `agy`, read-only, 2026-12-14, on commit `585e786b`. Codex, the contract's second reviewer, is paused, so Neon reviewed alone. The text is the reviewer's; only its links were made relative.

## Verdict

**approve** — no findings.

## Findings

None.

## Checked and fine

1. **S1 table, containment, git metadata, recursive reads, and Home preservation:**
   - `crates/atrium-core/src/policy/v4/evaluate/workspace.rs:42-108`: `ClearParts::authorized_by`, `clear_parts`, and `clear_path_parts` match S1's table per preset (`Careful`, `Normal`, `Trusted`, `FullAccess`) only when `PolicyInput.folder` is `Some(_)`, and keep rev 4's preset logic verbatim when `folder` is `None`.
   - `crates/atrium-core/src/policy/v4/evaluate/workspace.rs:114-283`: `writes_contained`, `Bounds`, and `named_entry` enforce:
     - `Move` requires at least two paths (and `targets.len() == paths.len()` with `SubjectPath` origins), so single-path moves and boundary-crossing moves in either direction ask in `Normal`.
     - Both the resolved canonical target and the named entry (parent folder resolved + final name, rejecting `""`, `.`, `..`, `~`, and unresolvable parents) must lie strictly inside `folder` (excluding `folder` itself and prefix-sharing siblings), so symlinks out, dangling symlinks out, symlinks outside pointing in, and intermediate links that escape all ask.
     - `Bounds::new` rejects relative folders and folders equal to or holding `home`; `Bounds::holds` compares `folder` byte-for-byte (wrong case fails closed) and checks `.git` (any component) and `git_dirs` folded via `fold_extended_component_tracked`, plus rejects folders holding a `git_dir` (covering `.git`, nested `.git`, `.GIT`, non-`.git` gitdirs, parent folders holding them, and linked worktrees whose gitdirs live outside).
   - `crates/atrium-core/src/policy/v4/evaluate.rs:2904-2990`, `crates/atrium-core/src/policy/v4/evaluate.rs:3084-3136`, `crates/atrium-core/src/policy/v4/evaluate.rs:4826-4922`: `RootRule::of(input)` and `recursive_root_ok` allow implicit-cwd and outside-home recursive reads for workspace threads while keeping home, ancestors of home, and roots equal to or holding Atrium paths or any credential/store path (existing or not) out of the first row; rev 4's S8 hard denies and `StoreHit` checks still run first, and Home threads (`folder: None`) retain rev 4's stricter root rule.
   - `crates/atrium-core/tests/m2s1_policy.rs:202-508`: covers the full S1 matrix on real main and linked worktrees, both with and without covering rules, with and without existing stores, and with odd gitdirs and rejected folders.

2. **rev 4 §1 step order and D-P003:**
   - `crates/atrium-core/src/policy/v4/evaluate.rs:114-192`: `decide_clear` runs steps 1–5 (`TooLarge`, `HardDenyHit`, winning `Deny` rule, `multiply_linked_file`, `Exhausted`) before checking uncovered `Unread` parts, where `FullAccess` returns `Allow { rule: None }` (D-P003) and every other preset returns `Ask`.
   - `crates/atrium-core/src/policy/v4/evaluate.rs:953-1006`: directory changes (D-218/D-219) disable Allow coverage (`AllowRules::None`) and clamp any `Allow` verdict to a non-rememberable `Ask` in every preset, `FullAccess` included.
   - `crates/atrium-core/src/policy/v4/evaluate.rs:5178-5183`: `finalize_exhausted_or_ask` clamps `Allow` to `Ask` so early exits that skipped the best-effort pass or directory-change checks cannot allow under `FullAccess`.

3. **Rules and workspace scope precedence:**
   - `crates/atrium-core/src/policy/v4/rules.rs:985-1009` and `crates/atrium-core/src/policy/v4/evaluate.rs:4803-4807`: rank order is `Thread` (0) > `Home`/`Workspace` (1) > `Global` (2), Deny runs before Allow at each rank, `RuleScope::Workspace` matches only when `call.workspace_id == Some(workspace_id)`, and `RuleScope::Home` requires `call.preset == Preset::Home && call.workspace_id.is_none()` so a Home rule never matches a workspace thread.
   - Covering Allow rules keep rev 4 authority for Clear parts, Store hits, and pinned `Unread(Program)` (D-224), while unscoped `Any` rules still cover no `Unread` part (D-223); tested in `crates/atrium-core/tests/m2s1_policy.rs:396-464` and `crates/atrium-core/tests/m2s1_policy.rs:512-606`.

4. **Daemon pairing, `create_rule`, and ledger:**
   - `crates/atrium-core/src/lib.rs:598-607` and `crates/atrium-core/src/policy/ledger.rs:144-204`: `ApprovalLedger::resolve` takes `Option<RuleScope>` and pins `RuleScope::Thread` to `key.thread`.
   - `crates/atrium-daemon/src/commands.rs:95-118` and `crates/atrium-daemon/src/commands.rs:243-261`: `remembered_scope` validates `RememberScope` against `thread.location` before calling the ledger, rejecting mismatched pairings with `ErrorCode::Invalid` while leaving the request open and creating no rule (tested in `crates/atrium-daemon/src/commands.rs:1008-1055` and `crates/atrium-daemon/tests/requests_fake.rs:345-389`).
   - `crates/atrium-daemon/src/commands.rs:711-724`: `create_rule` rejects `RuleScope::Workspace` with `ErrorCode::Invalid` when the workspace does not exist in the store (tested in `crates/atrium-daemon/tests/create_rule.rs:409-470`).

5. **Existing suites and `full_access_column`:**
   - Every diff in existing test suites is restricted to `ApprovalLedger::resolve` taking `Option<RuleScope>`, `RuleEvalContext.workspace_id: None`, or D-P003's FullAccess column on Unread rows (each citing D-P003).
   - `crates/atrium-core/tests/common_adversarial/mod.rs:564-582`: `full_access_column` only substitutes `any` when `floor == false` and `Home + Any` returned a non-rememberable `Unread` Ask, and strictly requires `full == Allow` in that case; fixed floors (`AskFixed`, `AskUnreadFloor`, `AskLinked`, `AskOrHard` in `m1_gate_bypasses.rs`, plus Exhausted/over-cap rows in `adversarial_m1_18.rs`) remain verified directly against `FullAccess` without loosening.

6. **Security page note:**
   - `app/src/ui/Security.tsx:41-43` matches `docs/contracts/m1-policy-rev4.md:266` §9 verbatim, with `app/src/ui/security.test.ts:129-136` updated to match.
