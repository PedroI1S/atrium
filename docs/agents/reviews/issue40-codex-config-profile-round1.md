# issue40-codex-config-profile review, round 1

**Reviewer:** Claude Sonnet 5.5 (cross-provider; the change is GPT-6.1 Sol's), read-only · **Commit:** `79378ef3`

**Verdict: approve.** No Critical, High or Medium findings. The two Low findings are dispositioned at the end.

## Answers

**1. Spellings.** Probed Codex 0.177.4 with `codex <flag> mcp list` and a throwaway `CODEX_HOME` (loads the config and runs the argument parser, no model contacted).
- `-pfoo`, `-p=foo`, `-p foo` and `--profile=foo` are accepted. `-p==foo` is rejected with "invalid value `=foo`", so Codex strips exactly one `=` after the short flag: `-p=NAME` means profile `NAME`, as the worker's `strip_prefix('=').unwrap_or(rest)` reads it.
- `-c profile=foo`, `-cprofile=foo`, `-c=profile=foo`, `--config profile=foo` and `--config=profile=foo` all reach the same legacy-profile check (`legacy profile = "foo" config is no longer supported`), so the parser accepts all five spellings.
- Atrium now yields `foo` for all 10 spellings Codex accepts, and the unit tests cover each.

**2. Misreads.** None realistic. The extra arguments go before `app-server --listen stdio://` (`adapter.rs:181`), with no `--` and no prompt among them. The scanner doesn't know which options take a value, so a value that looks like `-pX` (`-m -pfoo`) would be read as a profile; the old code had the same weakness for `--profile=x` and `-c=profile=x`, and no Codex option value starts with `-p` or `-c`. `-c`/`--config` consume their next argument, so `-c model=-pfoo` is not misread.

**3. Mutation proof.** With the original `cli_profile_override` in a scratch copy, four of the five new tests fail (`all_spellings_select_the_profile`, `explicit_option_keeps_precedence`, `last_valid_occurrence_wins`, `missing_argument_is_ignored`); e.g. `["--config","profile=first","--config","profile=last"]` gave `None` instead of `Some("last")`. The fifth only checks negative cases and passes with the old code, as expected.

**4. Owned paths and handoff.** Only `settings.rs` and the handoff change; no test reads `~/.codex`. The handoff is accurate, apart from its verification paragraph written before the build could run, which the orchestrator's note supersedes. "100 ordered pairs" is correct (10 × 10). `args_set_summary` already handles the long forms.

## Findings

1. **Low: `-c profile=…` is no longer valid in Codex 0.177.4.** Codex rejects every config-pair form of `profile` as legacy, so with those arguments Codex fails at startup while Atrium reads `foo`. The brief and issue require these forms, so this is correct for the task; it belongs with the profile-file mismatch below.
2. **Low: an empty `-p=` yields no profile**, as before. Codex's behaviour for it wasn't probed; harmless, since Codex either rejects it or uses the default profile.

## Profile-file mismatch (outside this task)

Confirmed. `codex --help` and `codex exec --help` describe `-p/--profile` as "Layer `$CODEX_HOME/<name>.config.toml` on top of the base user config", and Codex rejects `profile = …` in config as legacy ("use `--profile foo` with `foo.config.toml` instead"). `record_profile` (`settings.rs`, ~line 737) looks for `profiles.<name>` in the parsed config and never reads `<name>.config.toml`.

## What I ran
- The CLI probes above, and the mutation run in a scratch copy.
- `cargo +1.99.1 clippy --offline -p atrium-agents --all-targets -- -D warnings`: clean.
- `cargo +1.99.1 test --offline -p atrium-agents`: 351 passed, 0 failed (in a fresh target folder; a run reusing the mutant's target folder reported four stale failures).

Only read: `adapter.rs`, `record_profile`, `parse_profile_kv`. Scratch copies, the throwaway `CODEX_HOME` and the review target folders were removed; the worktree is unchanged.

## Disposition (orchestrator)
- **F1:** not a defect of this task; moved to the follow-up issue on the profile-file mismatch, with a note that the config-pair forms of `profile` are legacy in Codex 0.177.
- **F2:** no change: the behaviour is unchanged from `dev`, and either outcome on Codex's side is harmless.
