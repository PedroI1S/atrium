<!-- Reviewer: Claude Sonnet 5.5, read-only. Round 4 = agent/sol/M1-58-rust-1-100 d777e53..6996f8f. 2026-12-08. -->

# M1-58 review, round 3 (Sonnet)

## Verdict
**Approve.** Both round 2 nits are fixed, and nothing new was found at any severity. The new `nested_build_args` is correct and covered by the layout test; real `--profile` and `--target` probes both worked.

## Findings
None.

## Checked and fine
- **Profile mapping:** `debug` → `--profile dev`; `release` and custom names pass through as `--profile <name>`, replacing the old `release`-only `--release` case.
- **`--target` layout:** the target root is found by `.rustc_info.json` in the parent (plain `target/<profile>`) or the grandparent (`target/<triple>/<profile>`, adds `--target <triple>`); otherwise a clear "unsupported Cargo target layout" panic. The nested build always gets `CARGO_TARGET_DIR` set to the computed root.
- **Unit test:** `fake_bin_lookup` checks `debug`, `release`, custom `foo` and `<triple>/foo`: exact args, target root, `profile_dir`, `find_example`, and the no-fall-through case.
- **Full package runs:** `cargo test -p atrium-agents` passes on 1.99.1 and stable (`claude_adapter` 40, `codex_adapter` 25, `gate_withdraw` 3, `codex_policy_e2e` 4, `fake_bin_lookup` 1), no warnings.
- **Probes:** `cargo +stable test --profile foo --test gate_withdraw` (`CARGO_PROFILE_FOO_INHERITS=dev`, fresh target dir) built `foo/examples/*-fake` and passed; `cargo +stable test --target x86_64-unknown-linux-gnu --test gate_withdraw` built under `<triple>/debug/examples` and passed.
- **Allowed-names panic:** "unknown fake example: …; allowed examples: claude-fake, codex-fake".
- **Mtime comment:** present; states that the fakes import no `atrium_*` crate, so only their own source makes them stale, and when to change the rule.
- **Side effects:** worktree clean; only two probe target dirs outside the repo.
