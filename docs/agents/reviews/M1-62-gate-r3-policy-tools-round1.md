<!-- Reviewer: GPT-6.1 Sol via Codex (D-235), read-only. Round 1 = agent/opus/M1-62-gate-r3-policy-tools 0839737..697cf25. 2026-12-09. -->

# M1-62 review, round 1 (Codex Sol)

## Verdict

**request changes**

The supplied regression tests pass, but directory-derived link destinations, `git grep` pattern parsing, and several listed options still permit unmodeled file access or code execution. The additional cases below are code-traced findings, not newly executed reproductions: I preserved the read-only constraint and added no tests or files.

## Findings

### 1. Blocker — `git grep --no-index -- PATTERN` skips the actual recursive root

- **Where:** [trees.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/v4/tools/trees.rs:337), `git_grep`.
- **Cause:** The first operand becomes a Pattern only before `--`. After `--`, it becomes a Path, suppressing the implicit cwd root check. Git itself skips an initial separator and then consumes the pattern. See [Git 2.50 source](https://raw.githubusercontent.com/git/git/v2.50.0/builtin/grep.c).
- **Concrete cases, settings, and verdicts:** With cwd `$HOME`, `git grep --no-index -- PRIVATE` checks the nonexistent `$HOME/PRIVATE` tree while Git searches `$HOME`, including credentials. Code-traced verdicts: default Home asks; Home + Allow Any, Home + prefix `git grep`, and FullAccess reach **Allow**. Expected: non-rememberable Ask or HardDeny. The same omission hides a hard-linked credential beneath the cwd.
- **Fix:** Consume the first pattern operand regardless of an initial `--`; preserve the later path separator’s meaning. Add all-setting tests for this form and an implicit cwd containing a credential hard link.

### 2. Blocker — `ln` checks the link target but misses the derived destination filename

- **Where:** [command.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/v4/paths/command.rs:1961), `derived_names`; `dev/words.rs::derived_words`.
- **Cause:** For `ln -s`, the new logic checks relative targets against the destination directory, but never checks `<destination>/<basename(target)>` as a Write. Absolute targets bypass even that target-relative step. Hard links return before destination derivation. GNU `ln` derives this destination filename from the source basename. See [coreutils source](https://github.com/coreutils/coreutils/blob/master/src/ln.c).
- **Concrete cases, settings, and verdicts:** Given an ordinary attacker-controlled `/tmp/atriumd.service`, `ln -sf /tmp/atriumd.service ~/.config/systemd/user` replaces the individually protected service file. `ln -f /tmp/atriumd.service ~/.config/systemd/user` has the same destination gap. Code-traced verdicts: default Home asks; Home + Allow Any, Home + prefix `ln`, and FullAccess reach **Allow**. Expected: **HardDeny(`atrium-self`)**. No pre-existing symlink is needed.
- **Fix:** Resolve the derived destination entry as a Write for both symbolic and hard links, including `-t`, attached values, and implicit cwd destinations. Keep the relative-target check separately.

### 3. Blocker — Listed `curl --url` reads URL lists and implicitly creates output files

- **Where:** [tools.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/tools.rs:3655), `CURL_OPTS`.
- **Cause:** `--url` is modeled as inert Text. Since curl 8.13, `--url @filename` reads a URL list and implies `--remote-name` for its entries. Neither the input file nor these derived output destinations is modeled. This behavior is documented in the [curl manual](https://curl.se/docs/manpage.html#--url).
- **Concrete cases, settings, and verdicts:** With cwd `$HOME`, `curl --url @proj/urls`, where `proj/urls` contains `https://example.com/.npmrc`, writes `$HOME/.npmrc`. Code-traced verdicts: default Home asks; Home + Allow Any, Home + prefix `curl`, and FullAccess reach **Allow**. Expected: non-rememberable **Ask(`DerivedDestinations`)**. A derived output can also overwrite an existing link to `atrium-self` or a device.
- **Fix:** Remove `--url` from the inert list until its value syntax is modeled, or reject `@` values as Unread/DerivedDestinations and check their input paths. URL handling must also account for local `file:` reads.

### 4. Blocker — `git ls-files --exclude-per-directory` reads unmodeled files during traversal

- **Where:** [tools.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/tools.rs:4333), `GIT_LS_FILES_OPTS`.
- **Cause:** `--exclude-per-directory` is Text, although Git opens the named exclusion file under every visited directory. Checking its spelling once at cwd cannot cover those derived reads. Git constructs each filename by appending the value to the traversed directory. See [Git 2.50 source](https://raw.githubusercontent.com/git/git/v2.50.0/dir.c).
- **Concrete cases, settings, and verdicts:** From `$HOME/proj`, with an ordinary untracked `sub/file`, `git ls-files -o --exclude-per-directory=../../.ssh/id_rsa` initially names an innocuous nonexistent path relative to cwd, then opens `$HOME/.ssh/id_rsa` while visiting `sub/`. Code-traced verdict: **Allow** in default Home, Home + Allow Any, Home + prefix `git ls-files`, and FullAccess. Expected: HardDeny or non-rememberable Unread.
- **Fix:** Remove this option from the inert list or mark it Unread. A single Read-path classification does not cover its per-directory interpretation.

### 5. Major — Listed git options explicitly select configured executable commands

- **Where:** [tools.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/tools.rs:4176), `--alternate-refs`; [tools.rs](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/tools.rs:4528), archive `--format`.
- **Cause:** `git log/show --alternate-refs` can invoke `core.alternateRefsCommand`. `git archive --format=<name>` selects `tar.<name>.command`, a shell command. These are explicit option-selected execution paths, analogous to the removed `--ext-diff` options. See [git-log](https://git-scm.com/docs/git-log) and [git-archive](https://git-scm.com/docs/git-archive).
- **Concrete cases, settings, and verdicts:** In a repository with alternates and the corresponding configuration, `git log --alternate-refs` reaches **Allow in all four settings**. With `tar.custom.command` configured, `git archive --format=custom HEAD` asks in default Home but reaches **Allow** under Home + Allow Any, Home + prefix `git archive`, and FullAccess. Expected: non-rememberable Unread/code-runner Ask.
- **Fix:** Remove these entries or mark the execution-selecting forms Unread. Update their audit claims.

## Gate findings

- **1:** Fixed for the original patch/apply cases; explicit-operand HardDeny tests pass.
- **2:** Original copy-through-link and relative-target cases pass; directory-derived `ln` destinations remain unsafe (finding 2 above).
- **3:** Original cases pass; the initial-`--` form remains unsafe (finding 1 above).
- **5:** Original `--ext-diff`/`--textconv` cases pass; other listed execution-selecting options remain (finding 5 above).
- **6:** Original separate-word and linked device-output cases pass.
- **7:** Force-push protection passes, including bare `--recurse-submodules`.

## Checked and fine

- `m1_gate_r3_tools`: **18 passed**.
- `m1_gate_r2_tools`: **42 passed**.
- `m1_gate_bypasses`: **124 passed**, including all four required budget tests.
- `d208_a_deep_cd_chain_fits_the_budget`: **passed**.
- No §8 budget limits were changed. No additional HardDeny regression was identified in the inspected diff or executed regression suites.
- No files edited, created manually, or deleted; no commits made.