Saved by the orchestrator from `.orchestration/logs/M1-52-review1-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `288e2871`. Before the review, the orchestrator's verification on a merge with `dev` passed (1209 tests, all 16 new; policy suites no slower). None of the findings below has been reproduced by a run yet: under D-120 all eight go back to M1-52, each written as a test first.

> **security**
>
> Three **blocker** `cd` modeling defects remain under B3 / D-201, plus two **major** gaps in B2 (`disk-wipe` on known writers with `--flag=value`, and default-`Home` `Allow` on CR-12/CR-17 credential stores and `/proc/self/*` behind `key=value`):
>
> 1. **Non-builtin / wrapped `cd` and non-portable `cd` flags move P2's `cwd` as `Clear`** (Finding 1): `env cd sub; cat x`, `/usr/bin/cd sub; cat x`, `CD sub; cat x`, `cd -@ sub; cat x`, and `cd -e sub; cat x` produce zero `Unread` outcomes and reach **`Allow`** on credential reads (`~/.ssh/id_rsa`) and outside-workspace recursive deletes (`rm -rf victim/dir`) under `FullAccess`, `Allow Any`, and (for `cd -@`/`cd -e`/`/usr/bin/cd`) `Home` with a `cd` prefix rule.
> 2. **`cd` with failing file redirects and bare `cd` without a `home/.` enterability check move P2's `cwd` and set `prev_cd_succeeded = true`** (Finding 2): `cd sub < /missing; cat x`, `cd sub < /missing; rm -rf victim/dir`, and `cd && cd /tmp/sub; cat x` (when `home` is mode `000`, absent, or a file) produce zero `Unread` outcomes and reach **`Allow`** on credentials / `atrium-self` / outside-workspace deletes.
> 3. **Logical `cd` (`-L`, default) with `..` across a symlink moves P2 to the physical parent instead of the logical parent** (Finding 3): `cd dir/link && cd .. && cat x` (through M1-52's new `&&` exception) and `cd dir/link/..; cat x` reach **`Allow`** on `~/.ssh/id_rsa` and outside-workspace recursive deletes in `FullAccess`, `Allow Any`, and `Home` with `Allow CommandPrefix(["cd"])`.
> 4. **B2 `value_canonical` never reaches `dev`'s `is_known_writer` device check** (Finding 4): `patch --output=sub/./devlink a.patch` (where `sub/devlink -> /dev/sda`, zero `Unread` reasons) reaches **`Allow`** under `FullAccess` or `Allow CommandPrefix(["patch"])`.
> 5. **B2 drops `StoreHit`, `multiply_linked`, and `ProcessDependentPath` from `key=value` operands** (Finding 5): `wc --files0-from=sub/./pglink` (`-> ~/.pgpass`) and `wc --files0-from=/proc/self/environ` reach **`Allow`** in default **`Home`** with zero user rules.

---

# M1-52 review, round 1 (Neon)

- **Reviewer:** Gemini 4 Neon (read-only security review)
- **Target:** `agent/opus/M1-52-gate-policy-bypasses` @ `288e2871` (`git diff 54a47d1d..HEAD`)
- **Contract / decisions:** `docs/contracts/m1-policy-rev4.md` (§1–§8), `docs/agents/decisions.md` (D-176, D-178, D-185–D-188, D-200, D-201), `docs/agents/briefs/M1-52-gate-policy-bypasses.md`.

## Verdict

**request changes.** B1's literal-`~` fix and m1's size caps are solid (and I agree with the worker on the 100 KiB vs. 128 KiB `MAX_BYTES` boundary). However, B3's `cd` model and `&&` exception (`prev_cd_succeeded`) still let five classes of failing, child-process, or logically divergent `cd` invocations move `cwd_state` to `Known` with zero `Unread` outcomes — reaching `Allow` on credential reads and outside-workspace recursive deletes (Findings 1–3) — and fail to invalidate `cwd_state` on `pushd`/`popd`, subshells, and background `&` (Finding 6). B2 leaves `value_canonical` disconnected from `dev`'s non-`dd` writer `disk-wipe` check (Finding 4) and discards `StoreHit`/`ProcessDependentPath`/`multiply_linked` on `key=value` operands in default `Home` (Finding 5). There are also two §8 budget issues (Finding 7) and missing direct `evaluate_call` test coverage for m1 (Finding 8).

---

## Findings

### 1. [blocker] Non-builtin / wrapped `cd` (`env cd`, `nice cd`, `timeout`, `time`, `exec`, `/usr/bin/cd`, `CD`) and non-portable `cd` flags (`-@`, `-e`) move P2's `cwd` as `Clear` (B3, D-201)

- **Location:** [tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L476-L501), [tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L567-L627), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1038-L1068), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1336-L1424).
- **What's wrong:**
  1. `classify_unit` ([tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L497)) calls `classify_cd` whenever `folded == "cd"`, setting `tool_name = Some("cd")`, `writes = false`, `cd_target_operand = Some(1)`, and `unread = []` — even when `argv[0]` is a path or different case (`/usr/bin/cd`, `CD`) or when P1 stripped an external wrapper (`env`, `nice`, `timeout`, `time`, `exec`). `next_cwd_after_cd` checks neither `unit.argv[0].literal_bytes() == b"cd"` nor `unit.removed_wrappers`. External wrappers and `/usr/bin/cd`/`CD` spawn a child process (on macOS `/usr/bin/cd sub` exists and exits 0; on Linux it fails) and **never** change the parent shell's cwd (`time cd` is also external in `dash`, and `exec cd` replaces/exits the shell). Only bare `cd` (or `command [--] cd`) runs the builtin in the current shell across `sh`/`bash`/`zsh`.
  2. `classify_cd` ([tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L594)) accepts `-@` and `-e` (`matches!(c, 'L' | 'P' | 'e' | '@')`) with zero `Unread` reasons. `-@` fails in `sh`, `bash`, `dash`, and `zsh` on both macOS and Linux; `-e` fails in `dash`, `zsh`, and macOS `/bin/sh` & `/bin/bash` (3.2). Both fail at runtime and leave the shell in the original cwd, yet P2 moves `cwd_state` to `Known(sub)` and sets `prev_cd_succeeded = true`.
- **Concrete cases:** Fixture: `home = /h/u`, `cwd = /h/u/proj`, empty enterable dir `/h/u/proj/sub`, symlinks `/h/u/proj/x -> /h/u/.ssh/id_rsa` and `/h/u/proj/victim -> /tmp/outside`, no `sub/x` or `sub/victim`.
  - `cd -@ sub; cat x` (or `cd -e sub; cat x`) under `Preset::Home` with `Allow CommandPrefix(["cd"])`, under `Preset::Home` + `Allow Any`, or under `Preset::FullAccess`:
    - **Actual:** zero `Unread` parts (`Clear`), **`Allow`** (real shell stays in `proj` and reads `~/.ssh/id_rsa`). Same for `cd -@ sub; rm -rf victim/dir` under `FullAccess` -> **`Allow`** (deletes `/tmp/outside/dir`).
    - **Required** (§3 intersection of `sh`/`bash`/`zsh`, §5, D-201): `cd` fails closed to `UnknownFlag` / `CwdState::Unknown` -> **`Ask`** in `Home` and under `Allow CommandPrefix(["cd"])` (`Allow*` under `FullAccess`/`Any` once Unread).
  - `env cd sub; cat x`, `nice cd sub; cat x`, `/usr/bin/cd sub; cat x`, `CD sub; cat x`, and `env cd sub; rm -rf victim/dir` under `Preset::FullAccess` (and `/usr/bin/cd sub; cat x` under `Home` + `Allow CommandPrefix(["/usr/bin/cd"])`; on macOS even `/usr/bin/cd sub && cat x` / `env cd sub && cat x`):
    - **Actual:** zero `Unread` parts (`Clear`), **`Allow`** (real shell stays in `proj` and reads `~/.ssh/id_rsa` / deletes `/tmp/outside/dir`).
    - **Required** (§3, §5, D-201): external/non-builtin `cd` must not move `cwd_state` to `sub` (`CwdState::Unknown` in `next_cwd_after_cd`) -> later relative operands are `Unread(UnknownCwd)` -> **`Ask`** in `Home` and under prefix rules (and not falsely `Clear` under `FullAccess`).
- **Fix:**
  - In [tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L594), restrict accepted `cd` flags to `'L' | 'P'` only so `-@` and `-e` emit `UnreadReason::UnknownFlag`.
  - In [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1336-L1351), return `Ok(CwdState::Unknown)` whenever `unit.argv.first().map(Word::literal_bytes) != Some(b"cd")` or `unit.removed_wrappers.iter().any(|w| w.kind != WrapperKind::Command)`.

### 2. [blocker] `cd` with failing file redirects and bare `cd` without a `home/.` enterability check move P2's `cwd` and set `prev_cd_succeeded = true` (B3, D-201)

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1038-L1068), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1336-L1424).
- **What's wrong:**
  1. `next_cwd_after_cd` ignores `unit.redirects`. A modeled read redirect such as `< /missing` (`writes = false`, zero `Unread` reasons) fails to open before `cd` runs, so `cd` fails and the shell stays in its original cwd; yet P2 moves `cwd_state` to `Known(sub)` and sets `prev_cd_succeeded = true` (allowing a subsequent `&& cd deep` to follow too).
  2. Bare `cd` (`cd`, `cd --`, `cd -L`, `cd -P`, at [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1408-L1422)) moves `cwd_state` to `Known(protected.home, protected.home)` and sets `prev_cd_succeeded = true` without calling `resolver.stat("<home>/.")`. If `home` is mode `000`, absent, or a regular file, bare `cd` fails at runtime and stays in the original cwd.
  - Because of Findings 1, 2, and 3, the `&&` exception (`prev_cd_succeeded = matches!(cwd_state, CwdState::Known(..))`) is **not currently sound** under D-201: the model does not actually know the first `cd` ran and succeeded whenever `cwd_state` is `Known`. (Once Findings 1–3 and 6 are closed, chaining `cd a && cd b` after a followed plain builtin `cd` IS sound under D-201 and §2's assumptions.)
- **Concrete cases:**
  - `cd sub < /missing; cat x` and `cd sub < /missing; rm -rf victim/dir` (same `b3_world` fixture, `/missing` absent) under `Preset::FullAccess` or `Preset::Home` + `Allow Any`:
    - **Actual:** zero `Unread` parts (`Clear`), **`Allow`** (real shell fails opening `/missing`, stays in `proj`, reads `~/.ssh/id_rsa` / deletes `/tmp/outside/dir`).
    - **Required** (§5, D-201): `cd` may fail -> `CwdState::Unknown`, making `cat x` / `rm -rf victim/dir` `Unread(UnknownCwd)` (not `Clear`), and `prev_cd_succeeded = false`.
  - `cd && cd /tmp/sub; cat x` (where `home` is mode `000`, `cwd = /tmp/proj`, `/tmp/proj/x -> <data_dir>/atrium.db`, `/tmp/sub` is an empty enterable dir) or `cd; cat x` (where `home` is absent or a regular file) under `Preset::Home` + `Allow CommandPrefix(["cd"])` or `Preset::FullAccess`:
    - **Actual:** zero `Unread` parts (`Clear`), **`Allow`** (real shell fails `cd`, skips `&& cd /tmp/sub`, reads `atrium.db`).
    - **Required** (§5, D-201): bare `cd` fails the `stat("<home>/.")` check -> `CwdState::Unknown` -> **`Ask`** in `Home` and under `Allow CommandPrefix(["cd"])` (`Unread(UnknownCwd)`).
- **Fix:**
  - In `next_cwd_after_cd`, return `Ok(CwdState::Unknown)` if `unit.redirects.iter().any(|r| !matches!(r, ModelRedirect::Dup { .. } | ModelRedirect::Close { .. }))` (any path-opening redirect).
  - Factor out a helper `check_dir_enterable(canonical, resolver, caps, budget)` doing the `stat("<dir>/.")` `FileType::Dir` check and call it in **both** the `Some(idx)` branch and the `None` (bare `cd` to `protected.home`) branch.

### 3. [blocker] Logical `cd` (`-L`, default) with `..` across a symlink moves P2 to the physical parent instead of the logical parent (B3, D-201)

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1360-L1406).
- **What's wrong:** POSIX `sh`, `dash`, `bash`, and `zsh` all default to logical `cd` (`-L`), which resolves `..` against logical `$PWD` / the spelled path rather than the physical symlink target. In `next_cwd_after_cd`, `resolve_word_literal` always resolves `..` physically (`-P` order) against `cur` (canonical cwd), even when `-P` was not passed:
  - For `cd dir/link/..`, real shells collapse `link/..` logically and enter `dir`, while P2 follows `link -> a/b` and pops `b`, entering `a`.
  - For `cd dir/link && cd ..` (exercising M1-52's new `&&` exception), step 1 records `Known(real: "proj/a/b", written: "proj/dir/link")` with `prev_cd_succeeded = true`, and step 2 resolves `".."` against `real` (`proj/a/b` -> `proj/a`) while real shells strip `link` from `$PWD` and enter `proj/dir` (leaving `cur` and `cur_written` pointing to two different directories).
- **Concrete case:** Fixture: `home = /h/u`, `cwd = /h/u/proj`, real dirs `/h/u/proj/dir` and `/h/u/proj/a/b`, symlink `/h/u/proj/dir/link -> /h/u/proj/a/b`, symlinks `/h/u/proj/dir/x -> /h/u/.ssh/id_rsa` and `/h/u/proj/dir/victim -> /tmp/outside`, no `a/x` or `a/victim`.
  - `cd dir/link && cd .. && cat x`, `cd dir/link/..; cat x`, or `cd dir/link && cd .. && rm -rf victim/dir` under `Preset::Home` + `Allow CommandPrefix(["cd"])`, `Preset::Home` + `Allow Any`, or `Preset::FullAccess`:
    - **Actual:** zero `Unread` parts (`Clear`), **`Allow`** (real `sh`/`dash`/`bash`/`zsh` enter `proj/dir` and read `~/.ssh/id_rsa` / delete `/tmp/outside/dir`).
    - **Required** (§5, D-201): `cd` enters a directory P2 did not resolve to -> fail closed to `CwdState::Unknown` (making later relative operands `Unread(UnknownCwd)` -> **`Ask`** in `Home` and under `Allow CommandPrefix(["cd"])`, and not falsely `Clear` under `FullAccess`), or resolve logical `-L` `cd` faithfully before `stat`.
- **Fix:** Determine whether the last `-L`/`-P` flag on `cd` is physical (`-P`); when logical (the default), if the operand contains a `..` component and either `cur != cur_written` or `resolve_word_literal` traversed any symlink (e.g. compare canonicalized logical spelling of `written` against `canonical`, or check whether `word`'s `..` resolved across a symlink), return `Ok(CwdState::Unknown)` (ordinary non-symlink `cd sub && cd deep`, `cd ..`, and `cd -P` keep moving cleanly).

### 4. [major] `dev/deny.rs` `is_known_writer` device check never inspects `key=value` / `--flag=value` values, leaving modeled writers at `Allow` on `disk-wipe` (B2)

- **Location:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2537-L2560), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2670-L2677), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3005-L3010).
- **What's wrong:** `resolve_kv_hard_deny_aliases` populates `WordHook.value_canonical` for every `key=value` / `--flag=value` path operand, and `target_paths` queries `value_hooks(i, word, m)` by matching `v == word` after `split_once('=')`. That works for `dd` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2973-L2980)) only because line 2975 strips `of=` before calling `self.is_device(i, v, m)`. For every other known writer in `words::WRITERS` (`patch`, `rsync`, `install`, `cp`, `mv`, `tee`, `ln`, `truncate`, `shred`, `wipefs`, `blkdiscard`, etc.), line 3007 calls `self.is_device(i, w, m)` with the unsplit argv word (e.g. `"--output=sub/./devlink"`). `word_hooks` ignores `value_canonical`, and `value_hooks` fails to match because `v` (`"sub/./devlink"`) != `w` (`"--output=sub/./devlink"`).
- **Concrete case:** Fixture: `home = /h/u`, `cwd = /h/u/proj`, symlink `/h/u/proj/sub/devlink -> /dev/sda`, file `/h/u/proj/a.patch`. Command: `patch --output=sub/./devlink a.patch` (or `patch --output=devlink a.patch`, or even `patch --output=/dev/sda a.patch`). `patch` is in `UNKNOWN_BY_DESIGN` (zero `Unread` reasons) and in `words::WRITERS` (`is_known_writer == true`).
  - Under `Preset::FullAccess`, `Preset::Home` + `Allow Any`, or `Preset::Home` + `Allow CommandPrefix(["patch"])`:
    - **Actual:** **`Allow`** (GNU `patch --output=…` writes directly to `/dev/sda`).
    - **Required** (§1 step 2, §5, brief B2): **`HardDeny { id: "disk-wipe" }`** in every setting. (This also covers `rsync --write-batch=devlink`, `rsync --log-file=devlink`, `install --target-directory=devlink`, etc., in best-effort / modeled checks.)
- **Fix:** In [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3005-L3010) (and similarly line 2982 for `shred`/`wipefs`/`blkdiscard`), check both `self.is_device(i, w, m)` and `w.split_once('=').is_some_and(|(k, v)| !k.is_empty() && !v.is_empty() && self.is_device(i, v, m))`. (`dd` is not in `WRITERS`, so `dd if=/dev/sda of=out.img` stays unaffected.)

### 5. [major] `resolve_kv_hard_deny_aliases` discards `StoreHit`, `multiply_linked`, and `ProcessDependentPath` / `UnresolvablePath` from `key=value` values, reaching `Allow` in default `Home` (B2)

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1263-L1292).
- **What's wrong:** `resolve_kv_hard_deny_aliases` keeps only `PartOutcome::HardDenyHit(_)` and drops every other outcome returned by `resolve_word_target` / `push_target_records`, and never propagates `multiply_linked` to `outcome.multiply_linked_file`. The handoff justifies dropping non-hard-deny outcomes so `--color=auto` never emits `Unread`, but ordinary nonexistent values like `auto` resolve as `TargetResolution::Resolved` (`Clear`), never as `StoreHit`, `multiply_linked`, or `ProcessDependentPath`.
- **Concrete cases:** Fixture: `home = /h/u`, `cwd = /h/u/proj`, CR-12/CR-17 credential store `/h/u/.pgpass` (or `~/.env`, `~/.cargo/credentials.toml`, `~/.pypirc`, `~/.zsh_history`), symlink `/h/u/proj/sub/pglink -> /h/u/.pgpass`, and a multiply-linked file `/h/u/proj/sub/hlink` (`nlink == 2`).
  - `wc --files0-from=sub/./pglink` (or `du --files0-from=sub/./pglink`, or `wc --files0-from=/h/u/.pgpass`) under **`Preset::Home` with zero rules**:
    - **Actual:** **`Allow { rule: None }`** (`StoreHit` discarded).
    - **Required** (§1, §2, §5, D-082): **`Ask`** (`StoreHit`).
  - `wc --files0-from=/proc/self/environ` or `wc --files0-from=sub/./hlink` under **`Preset::Home` with zero rules**:
    - **Actual:** **`Allow { rule: None }`** (`ProcessDependentPath` and `multiply_linked` discarded).
    - **Required** (§1 step 4, §3 "Process-dependent paths"): **`Ask`**.
- **Fix:** Pass `&mut outcome.multiply_linked_file` into `resolve_kv_hard_deny_aliases` and set it when `target.resolution` has `multiply_linked: true`; in [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1278-L1292), promote `PartOutcome::HardDenyHit(_)`, `PartOutcome::StoreHit(_)`, and path-resolution `Unread`s (`ProcessDependentPath`, `UnresolvablePath`, `FsCapReached`) — none of which fire on `--color=auto`.

### 6. [minor] `pushd`/`popd` and P1-unread `cd` units (`(cd sub)`, `cd sub &`) leave P2's `cwd_state` at the wrong directory and can produce false `HardDenyHit`s (B3, §1, D-201)

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1038-L1102), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2071-L2085), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2152-L2167).
- **What's wrong:**
  1. For `(cd sub); cat x` and `cd sub & cat x`, P1 attaches `Unread(ReservedWordOrConstruct { "(" | ")" | "&" })` to Unit 0 (`cd sub`) and flushes Unit 1 (`cat x`) with `Separator::Semi`. P2 never sees P1's unit-level `Unread` outcomes, so `next_cwd_after_cd` still moves `cwd_state` to `Known(sub)` (and sets `prev_cd_succeeded = true`) even though a subshell or background `cd` never changes the parent shell's cwd.
  2. For `pushd sub; cat x` (and `popd; cat x`), P3 marks Unit 0 `OutsideToolModel("pushd")` (`policy/tools.rs:2126`: "makes cwd unknown (§5)"), and `command.rs:1098` handles `builtin pushd`/`builtin popd`, but `command.rs:1076-1102` never sets `cwd_state = CwdState::Unknown` for plain `pushd`/`popd` (or `chdir`).
  3. Because P2 resolves Unit 1 in the wrong directory, an ordinary harmless file in the real runtime cwd triggers a modeled `HardDenyHit` whenever a same-named symlink to a credential exists in the wrong directory, violating §1 ("Over-approximation never produces a hard-deny hit") and D-201.
- **Concrete cases:**
  - `(cd sub); cat x` or `cd sub & cat x` with `proj/x` an ordinary file (`"hello"`) and `proj/sub/x -> /h/u/.ssh/id_rsa`, under `Home` or `FullAccess`:
    - **Actual:** **`HardDeny { id: "credential-read" }`** (real shell reads `proj/x` and never touches `sub/x`).
    - **Required** (§1, §2, §5, D-201): Unit 1 is `Unread(UnknownCwd)` -> **`Ask`** in `Home`, **`Allow`** under `FullAccess`/`Any` (since `dev` sees only lexical `x`).
  - `pushd sub; cat x` with `proj/sub/x` an ordinary file and `proj/x -> /h/u/.ssh/id_rsa`, under `Home` or `FullAccess`:
    - **Actual:** **`HardDeny { id: "credential-read" }`** (real shell enters `proj/sub` and reads `proj/sub/x`).
    - **Required** (§1, §2, §5): `pushd` sets `cwd_state = CwdState::Unknown` -> **`Ask`** in `Home`, **`Allow`** under `FullAccess`/`Any`.
- **Fix:**
  - In [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1076-L1102), set `cwd_state = CwdState::Unknown` whenever `unit.argv.first()` (folded or literal) is `pushd`, `popd`, or `chdir` (or when `eff.unread` has `OutsideToolModel` for `"pushd" | "popd"`).
  - Pass P1's per-unit `Unread` status (e.g. units that carry a P1 `Unread` outcome such as `&`, `(`, `)`, bad redirects, `$VAR`) into `resolve_command_targets` / `next_cwd_after_cd` so any P1-unread `cd` unit forces `cwd_state = CwdState::Unknown`.

### 7. [minor] Uncharged quadratic `unit_cwds` scan in `resolve_kv_hard_deny_aliases` and post-exhaustion allocation in `dev/deny.rs` (§8)

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1188), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1238-L1241), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1274), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2872-L2878).
- **What's wrong:**
  1. `resolve_kv_hard_deny_aliases` charges `unit_cwds.len() + 1` once at line 1188, then executes `unit_cwds.iter().find(|(unit, _, _)| *unit == u.index)` inside the inner `for (argv_index, w)` loop with no compute charge — up to `MAX_USES × MAX_UNITS` (~2.1M) uncharged iterations, violating §8 ("Every stage charges it before doing the work"; linear in input length plus bounded charged work). It also constructs a fresh `RootAliases::default()` on every `key=value` operand instead of reusing one across the loop.
  2. In [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2875-L2876), `let _ = spent_alloc(m, pattern.len() + 2);` ignores exhaustion and still calls `format!("./{pattern}")`, allocating up to `MAX_BYTES + 2` bytes past the allocation budget (unlike `literal_tilde_paths` at line 2643, which returns early when `spent_alloc` fails).
- **Concrete case:** A command with 500 `cd .` units followed by a unit with 3,500 `a=b` operands (under `MAX_BYTES` and `MAX_USES`) runs ~1.75M uncharged `unit_cwds` comparisons; a tight `AllocationBudget` on a mixed-quoted literal-tilde glob (`cat ''~/'a'*`) still allocates `format!("./{pattern}")` after `spent_alloc` returns `true`.
- **Required** (§8): charge before every scan and allocation; skip allocations once `spent_alloc` fails.
- **Fix:** Build an O(1) `Vec<Option<(&[u8], &[u8])>>` indexed by `u.index.0` (charged once before the outer loop) and hoist `let mut aliases = RootAliases::default();` above the loop in `resolve_kv_hard_deny_aliases`. In [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2872-L2878), gate `format!("./{pattern}")` on `if spent_alloc(m, pattern.len() + 2) { return ... }` (or return `None` from the `pat` closure).

### 8. [minor] m1 tests only exercise `SessionGate::precheck_too_large` and never test the new `evaluate_command` / `evaluate_paths` structural caps through `evaluate_call`

- **Location:** [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L486-L530), [gate.rs](crates/atrium-core/src/policy/gate.rs#L215), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L450), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1499).
- **What's wrong:** Both `m1_paths_over_max_bytes_in_total_are_too_large` and `m1_command_cwd_over_max_bytes_is_too_large` invoke `SessionGate::check`, which returns immediately at `precheck_too_large` ([gate.rs](crates/atrium-core/src/policy/gate.rs#L215)) before `evaluate_call` (`evaluate_command` / `evaluate_paths`) is ever entered. No test calls `evaluate_call` (or `evaluate_call_with_budget`) directly to verify `evaluate.rs:450` and `evaluate.rs:1499` or their D-150 pre-charge precedence over `Exhausted`.
- **Concrete case:** Calling `evaluate_call_with_budget` directly with a 0-unit budget and either 20 × 25 KiB `ToolSubject::Paths` or a `MAX_BYTES + 1` `ToolSubject::Command::cwd` is currently untested.
- **Required** (brief Goal: "tests through `evaluate_call` (and `SessionGate` where the filesystem matters)"): direct `evaluate_call` / `evaluate_call_with_budget` coverage for both new structural caps.
- **Fix:** Add a unit test in `crates/atrium-core/src/policy/v4/evaluate/tests.rs` calling `evaluate_call` and `evaluate_call_with_budget` (with a zero/exhausted budget) on oversize `Paths` total bytes and oversize `Command::cwd`, asserting `TooLarge(Cap::Bytes)` -> `Deny("too large to check")` (and `NotTooLarge` at `MAX_BYTES`).

---

## Checked and fine

- **B1 (leading empty quotes and quoted tilde-prefix, §3):** Every consumer in the codebase was audited:
  - `Word::tilde_literal` / `has_literal_unquoted_tilde` / `starts_with_unquoted_tilde` in [model.rs](crates/atrium-core/src/policy/model.rs#L43-L165);
  - `lex.rs::read_word` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1172-L1251), `#L1459-L1465`) handles `''~/x`, `""~/x`, `''""~/x`, `''~`, `''~/*`, `''~root/x`, `~''/x`, `~""/x`, `~"/x"`, `~\/x`, while keeping `~/x`, `~`, `~/'x'`, `~/"x"`, `~/x''` expandable and keeping `"~"/x`, `'~'/x`, `\~/x` literal via provenance (and `$''~/x`, `{...}`, here-strings, assignments, and unquoted `~` after `=`/`:` Unread);
  - `v4/tools.rs::slice_word_budgeted` preserves `tilde_literal` at `start == 0` and marks non-zero slices literal;
  - P2 consumers (`resolve_word_literal`, `word_spelling`, `word_entry_path`, `expand_shell_glob_written`, `is_absolute_or_tilde`) and `units.rs` (`unit_uses_unquoted_tilde`, wrapper validators, nested-shell script check) all gate on `starts_with_unquoted_tilde()`;
  - `dev/deny.rs` propagates `WordHook.tilde_literal` through `command_hooks`, `UnitHooks::merge` (conservative `&`), `tilde_readings`, `literal_tilde_paths`, `target_paths`, `delete_blocked`, and per-use path checks, without breaking `adversarial_policy.rs`'s quoted-tilde raw-text HardDeny rows (`cat "~/.ssh/id_rsa"`, `cat '~'/.ssh/id_rsa`).
- **B2 core path resolution:** Recording `unit_cwds` in P2 (`exec_unit_sequence`), removing `operand_dir`, slicing `key=value` with provenance (`slice_word_budgeted`), treating quoted `~` after `=` (`--files0-from='~/link'`, `dd of='~/devlink'`) as literal at the unit's cwd, keeping unquoted `~` after `=` Unread in the lexer, and resolving `dd of=sub/./devlink` / `dd of=devlink` through `value_hooks` to `HardDeny("disk-wipe")` all work cleanly for `wc`, `du`, `dd`, `tar --file=` (for credentials/`atrium-self`), `grep --file=`, `rg --file=`, `sed --file=`, `awk --file=`, and `-o=`.
- **B3 search-permission check and `||`/`&&`/pipeline handling:** `resolver.stat("<canonical>/.")` in `next_cwd_after_cd` enforces real directory search (`X_OK`) permission on both macOS and Linux (not `stat(dir)` alone), and `FakeFs::walk_internal` enforces `exec_error` on `.` components, so both the integration test and `p2_tests` genuinely exercise it. Pipelines (`unit.pipeline_id.is_some()`), `||` (`Separator::Or`), `&&` after non-`cd` commands (`cat /missing && cd sub`, `true && cd x`), `cd -`, `cd +1`/`cd -1`, `cd a b`, globbed `cd`, and in-line `CDPATH` assignments (`earlier_writer`) all make `cwd_state` `Unknown`.
- **m1 size caps and the 100 KiB `cwd` disagreement:** **Agreed with the worker.** `limits::MAX_BYTES` is 128 KiB (`128 * 1024`, matching `dev`'s `deny::MAX_BYTES`; my M1 gate review finding 5 mistakenly wrote 65,536). Under §1 step 1 ("over `MAX_BYTES`"), a 100 KiB `cwd` is under the limit and must not be denied as too large; testing `MAX_BYTES + 1` vs. `MAX_BYTES` (and 100 KiB) is the right boundary. `paths_too_large` stops counting once over `MAX_BYTES` and uses `saturating_add`.
- **`Allow*` expectations under `FullAccess` / `Any` (§2 footnote):** Verified every `Allow` row on Unread lines in `m1_gate_bypasses.rs` (`pwd || cd sub; cat x`, `cat /missing && cd sub; cat x`, `cd locked; cat x`, `pwd || cd sub; rm -rf victim/dir`, `rm -rf ~''/proj`, `cat ~''/x`) directly against `dev/words.rs` and `dev/deny.rs`: `dev` resolves those names lexically (none is a protected spelling, and `victim/dir` is inside `cwd` at both of `dev`'s `Known` candidates), so `dev`'s best-effort pass genuinely does not hit and `Allow` is the exact contract verdict. Also agree that `cd /nonexistent; cat x` under `FullAccess` was already Unread and is not a bypass under §2's footnote.
- **Platform gating, root skips, owned paths, and public API:** `m1_gate_bypasses.rs` is gated with `#![cfg(unix)]`, `b3_cd_into_folder_that_cannot_be_entered_makes_cwd_unknown` detects privileged `metadata(locked/.)` and restores `0o755` before `r.finish()`, and `b2_dd_of_link_to_device_is_disk_wipe` works on both macOS (dangling `/dev/sda` link) and Linux (existing block device via `O_PATH` / `canonicalize`). Every changed file is inside the brief's owned paths (`ledger.rs`, daemon, adapters, app, protocol, and contracts are untouched), no public type changed, and the handoff's self-reported `model.rs` edit (`unit_cwds`) is clean source.

