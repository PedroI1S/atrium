# Issue 70 review, round 3

**Reviewer:** GPT-6.3 Astra via Codex
**Commit:** `3e11fb102c784d3041b647c6b51ef347e63cb16a`
**Verdict:** **request changes**

## Round 2 finding

**Fixed for both reported cases.** `settings_of_what_is_no_remote_do_not_stop_a_push` passes at HEAD and fails with `4e5d178a`'s `push.rs`, with exit code 2 for both `/abs` and the empty name.

However, the assumption that Git ignores every setting under an empty remote name is incorrect. The new filter introduces the first finding below.

## New findings

### 1. High — An empty remote subsection can still cause a write through a symbolic ref

**Location:** `crates/atrium-git/src/push.rs:207–217`

**Reproduced:** Yes, through Atrium's `push_spec` and `push`, with Git 2.56.1.

Git associates `remote..fetch` with a remote named `.fetch`. The new filter unconditionally skips the empty name extracted from that configuration key.

A failing configuration, where `U` stands for the URL of a local bare repository, is:

```ini
[remote "origin"]
    fetch = +refs/heads/*:refs/remotes/origin/*
[url "U"]
    insteadOf = origin
[remote ".fetch"]
    url = U
[remote ""]
    fetch = +refs/heads/*:refs/remotes/x/*
```

Make `refs/remotes/x/main` symbolic to `refs/heads/dev`, with `dev` behind `main`. Atrium previews `U`, returns `Ok(true)` from `push`, and moves `dev` to `main`'s commit through the symbolic ref.

I reproduced the same result when `origin` obtains its URL from `.git/remotes/origin` or `.git/branches/origin` instead of the rewrite. Round 2's implementation refused all three cases.

**Suggested fix:** For `remote..fetch`, check the effective remote `.fetch` when Git lists it, then apply the existing URL and symbolic-ref checks. Keep skipping genuinely ignored names. Add regression tests covering the alias and asserting that the other branch and its reflog remain unchanged.

I verified this correction in the temporary copy. All three cases were refused, and the new round 2 regression test still passed.

### 2. High — An empty subsection can redirect the push away from the previewed URL

**Location:** `crates/atrium-git/src/push.rs:99–110`

**Reproduced:** Yes, through Atrium with Git 2.56.1. This also reproduces with `origin/dev`'s `push.rs`.

Configure two distinct local bare repositories, one at the relative path `.url` and another at `U`.

```ini
[remote "origin"]
    url = .url
    fetch = +refs/heads/*:refs/remotes/origin/*
[remote ""]
    url = U
```

Git lists `.url` as a remote. The configuration-key check misses it because the key is `remote..url`. Atrium previews `.url`, returns `Ok(true)`, and pushes to `U`, leaving the previewed repository empty. The equivalent `.pushurl` case also reproduces.

This violates S4's fixed-point requirement. The defect predates this patch, but the affected check was rewritten here, and the remote set needed to fix it is now available.

**Suggested fix:** Also reject `remotes.contains(url.as_bytes())` before accepting the expanded URL. Retain the existing configuration-key and legacy-file checks. Add regression tests for `.url`, `.pushurl`, and `.fetch`.

I verified that this additional check refuses all three collisions.

## Long-target test

**Still proves its name on both systems.** The three-component macOS target occupies 1,275 bytes as a JSON string, exceeding `shown()`'s 1,024-byte budget. The test requires the ellipsis, the intact advice, and compliance with the overall message limit.

I ran both target lengths on Linux. Removing truncation caused the three-component case to fail its ellipsis assertion and the eleven-component case to fail its size assertion at 4,819 bytes. I did not run macOS itself.

## What I ran

- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo clippy -p atrium-git --all-targets --locked --offline -- -D warnings` passed.
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo test -p atrium-git --locked --offline --no-fail-fast --quiet` reported 259 distinct passes and two expected `unsafe root ancestor` failures, plus the passing child re-execution.
- Isolated Git 2.56.1 probes covering remote-name normalization, non-UTF-8 bytes, control characters, empty names, slash-prefixed names, legacy remotes, and newline-containing names. Git rejected literal newlines in configuration keys. I found no additional bypass among those cases.
- Rust reproductions against HEAD, round 2's `push.rs`, and `origin/dev`'s `push.rs`, plus the proposed corrections and truncation mutants in the temporary copy.
- `git diff --check` passed. The tracked worktree remained clean.

**Cleanup limitation:** Automatic approval rejected deletion of the temporary review copy with `approval request failed`, including the explicit approval retry. I did not work around the denial. The 463 MiB temporary copy remains.

## What I only read

- The complete post-round-2 diff, the full production and test changes against `origin/dev`, the round 2 review, brief, handoff, and relevant contract provisions.
- Native macOS behavior and Git 2.39 compatibility. The host and CI results were supplied by the orchestrator.