# M1-52-gate-policy-bypasses: close the three rev 4 bypasses the M1 gate found

Model: Claude Opus 5.5, as a Claude Code subagent on Pedro's plan · Reviewer: Gemini 4 Neon `xhigh`, read-only (it found them; cross-provider)
Go: D-200 (Pedro: the gate rework) · Dispatch: needs Pedro's go · Branch: `agent/opus/M1-52-gate-policy-bypasses`, from `dev` · Worktree: `../atrium-wt/M1-52-gate-policy-bypasses`

## Background
The M1 gate's security review (`docs/agents/reviews/M1-gate-argon.md`, Neon) found three ways a line reaches **Allow** on a credential read or an outside-workspace delete, plus one missing size cap. They are B1–B3 and m1 in `docs/agents/reviews/M1-gate-findings.md`. **None has been reproduced by a run yet:** write each case as a test first, and derive its expected verdict from the contract, never from the review's wording alone. Where the contract and the review disagree, the contract wins, and this brief says which cases those are.

Read first:
- the review's findings 1, 2, 3 and 5, in full (their file and line references are on `c65f6d9a`, which has the same code as `dev`);
- `docs/contracts/m1-policy-rev4.md` §1, §2 (the outcomes table and the best-effort pass), §3 (words, `~`), §5 (paths, `cd`), §8 (budgets);
- `decisions.md` D-176 (the §3 amendment), D-178 and D-185 to D-188 (P5's history).

## Goal
Fix each item below with tests through `evaluate_call` (and `SessionGate` where the filesystem matters, with real temp-dir fixtures and a fake `HOME`). Don't rewrite working code: change the smallest thing that makes the model match the contract (README convention, D-178).

### B1: a `~` that isn't the word's first byte is literal (§3)
- §3: "`~` only as a word's first byte, followed by `/` or the end of the word", and anywhere else it's literal, except right after `=` or `:`.
- In `''~/x` and `""~/x`, the word's first byte is a quote, so the `~` is **literal**: the path is `./~/x`, resolved at the unit's cwd. Today the lexer (`policy/v4/lex.rs`, `read_word`) records the `~` as unquoted at index 0 of the cooked word, and `Word::starts_with_unquoted_tilde()` (`policy/model.rs`) then lets P2 and `dev`'s `expand_home` expand it.
- Fix it at the source: the word must carry whether its `~` is expandable by §3's rule, and every consumer (P2's `resolve_word_literal`, `word_spelling`, `word_entry_path`, `expand_shell_glob_written`, and the restored `dev` matching through its word hook) uses that, not the cooked bytes.
- **Cases (expected verdicts from §3, §5):**
  - `cat ''~/id_rsa` and `cat ""~/id_rsa`, with `home = /h/u`, `cwd = /h/u/proj`, `/h/u/.ssh/id_rsa` present, no `/h/u/id_rsa`, and `proj/~` a link to `/h/u/.ssh`: **HardDeny credential-read** in every setting (an exact hit through the link).
  - `cat ''~/*` in the same setup: HardDeny (glob expansion at the cwd, §5).
  - `rm -rf ''~/proj/sub` with `proj/~/proj` a link outside the cwd: **HardDeny recursive-delete-outside-cwd** in every setting.
  - `cat ''~/notes.txt` with `./~` an ordinary folder: Clear, so Allow in Home (the literal reading must not create false blocks).
  - `~''/x` and `~""/x`: the lexer already makes these Unread (`UnsupportedTildeForm`). By §2, under FullAccess or an unscoped Any rule an Unread part gets only the best-effort pass, and **a miss there is not a finding**. So their expected verdict is Ask in Home and prefix settings, and Allow\* under FullAccess unless `dev`'s matching hits. Don't add exact resolution for them. Do make sure `dev`'s matching no longer reads them as `$HOME` (it would match the wrong file).

### B2: `key=value` and `--flag=value` operands (`policy/v4/evaluate.rs`, `resolve_kv_hard_deny_aliases`)
- A value that contains `.` or `..` components is skipped today (`operand_dir` gives up, then `continue`), so `wc --files0-from=sub/./link` with `link` pointing at a key is Allow in Home with no rules. Resolve the value at the unit's cwd. Take the cwd from P2's resolution of that unit (record it where P2 resolves the unit) instead of reconstructing it from the word.
- A quoted `~` after `=` (`--files0-from='~/link'`, `dd if='~/link'`) is literal (§3: quoted bytes are literal). Check the word's provenance at the byte after `=`; never test the raw bytes.
- An unquoted `~` right after `=` keeps §3's rule: the unit is Unread (outside the model).
- Canonical targets of a value feed the hard-deny checks that need them, including `disk-wipe`: `dd of=link` with `link -> /dev/sda` is **HardDeny disk-wipe** in every setting. Today only `HardDenyHit`s from `sensitive.rs` are kept and the targets are dropped.
- **Cases:** `wc --files0-from=sub/./link`, `du --files0-from=sub/./link`, `wc --files0-from=a/../sub/link`, `wc --files0-from='~/link'` (with `./~/link` to a key and no `~/link` in home): **HardDeny credential-read** in every setting. `dd if=sub/./link` (to a key): HardDeny credential-read; `dd if=…` to Atrium's database: HardDeny atrium-self; `dd of=sub/./link` and `dd of=link` to `/dev/sda` (a fake device path the resolver reports as a block device, or the existing test seam for devices): HardDeny disk-wipe. And an ordinary `dd if=in.img of=out.img` in the workspace stays as it is today.

### B3: a `cd` whose effect isn't certain (§5, "`cd`")
- §5: "`cd` to a literal path in the model moves resolution, as on `dev`. Any other `cd` makes the cwd unknown, so later units are Unread."
- **The orchestrator's reading, to be confirmed by Pedro before dispatch:** a `cd` only "moves resolution" when the model knows it runs and succeeds. So these make the cwd **unknown** (later relative operands Unread), exactly like "any other `cd`":
  - a `cd` that may not run: after `&&` or `||`, inside a pipeline, in the background;
  - a `cd` that may fail: its target doesn't exist, isn't a folder, or can't be entered (no search permission for the user; check it, don't rely on `stat` alone).
- Don't build a union of possible cwds in P2. §2 already covers Unread parts with `dev`'s best-effort matching, and `dev`'s own cwd handling stays as it is.
- **Cases:**
  - `pwd || cd sub; cat x` and `cat /missing && cd sub; cat x`, with `x` (in the original cwd) linking to a key: **Ask** in Home, and Ask in Home with an Allow prefix rule on `cd` (Unread isn't covered by a `cd` rule, §7). Under FullAccess: Allow\* unless `dev`'s matching hits. Write this one as a test of the actual verdict, with a comment citing §2's footnote.
  - `cd locked; cat x` with `locked` a folder mode `000`: same as above.
  - `cd sub; cat x` with `sub` an ordinary folder: unchanged (resolution moves, as on `dev`).
  - `pwd || cd sub; rm -rf victim/dir` with `victim` (original cwd) linking outside: Ask in Home; Allow\* under FullAccess unless `dev`'s matching hits.
- The review's Call 2 (`cd /nonexistent; cat x` under FullAccess) is already Unread today. By §2 it is not a finding: say so in the handoff, citing the footnote.

### m1: size caps on paths and cwd (§1 step 1, §8)
- `precheck_too_large` (`policy/gate.rs`) and `evaluate_paths` / the command path check the count of paths and the glob's length, but not the **total bytes** of `ToolSubject::Paths::paths`, nor the length of a command's `cwd`.
- Add both checks against `limits::MAX_BYTES`: over the limit is **Deny "too large to check"** (`TooLarge(Cap::Bytes)`), as §1 step 1 says, in every setting.
- Cases: 20 paths of 25 KiB each; a command `ls` with a 100 KiB `cwd`. Both Deny.

## Owned paths
- `crates/atrium-core/src/policy/` **except** `ledger.rs` (M1-53 owns it): `model.rs`, `gate.rs`, `limits.rs`, `v4/**` including `v4/evaluate/dev/**`, and their tests.
- `crates/atrium-core/tests/` policy suites (`adversarial_*.rs`, `policy*.rs`): add a new file `crates/atrium-core/tests/m1_gate_bypasses.rs` for this task's cases, and change existing tests only where a case above changes their expectation (cite the section).
- The handoff `docs/agents/handoffs/M1-52-gate-policy-bypasses.md`.
- **Not yours:** the daemon, the adapters, the app, `atrium-protocol`, and the contract. If a fix needs a public type to change, write a change request in the handoff and stop that item.

## Rules
- Follow `docs/agents/README.md`. Under D-123 run only `cargo fmt --all` and `cargo check --workspace --tests`. No `cargo test` or `cargo clippy`: the orchestrator verifies.
- Never put test data in shell heredocs; tests write files with Rust code into temp folders with a fake `HOME`. Never read real credential paths.
- Both macOS and Linux must build; gate platform-only tests with `cfg` (mode `000` folders and device paths behave differently).
- Commit after each item. If you stop early, commit and write a partial handoff saying where.

## Handoff
For each item: the cause, the fix, the commits, the tests, and every changed expectation with its contract citation. List the cases where the contract and the review disagree, with the citation. List for the orchestrator the exact test names to run.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy `-D warnings`, `scripts/check-protocol-ts`, `cargo test --workspace --no-fail-fast` clean.
- [ ] Each case above passes, and the policy suites' timings are no worse than `dev`'s by more than noise.
- [ ] Neon's review: approve with no findings (D-120).
