# Issue 70 review, round 4

**Reviewer:** GPT-6.3 Astra via Codex
**Commit:** `f69718691a9c78cb38cbd112a6e690511891cea5`
**Verdict:** **request changes**

## Round 3 findings

1. **Fixed.** Restoring the old empty-name filter makes the new `.fetch` regression test fail with `Ok(())`.
2. **Fixed.** Restoring the old URL check makes the new collision test accept `.url`, `.pushurl` and `.fetch`.

Each mutant still passes the other regression test.

## New findings

### 1. Low — An unrelated `.fetch` remote can prevent a safe push

**Location:** `crates/atrium-git/src/push.rs:217,252–255`
**Reproduced:** Yes, with Atrium and Git 2.56.1.

Create two local bare repositories named `dest` and `dest` followed by a literal newline and `other`. Configure:

```ini
[remote "origin"]
    url = dest
    fetch = +refs/heads/*:refs/remotes/origin/*
[remote ".fetch"]
    url = "dest\nother"
[remote ""]
    fetch = +refs/heads/*:refs/remotes/x/*
```

Make `refs/remotes/x/main` symbolic to `refs/heads/dev`.

HEAD refuses the preview because `pushes_to` splits the single URL at its embedded newline and finds `dest`. Round 3 accepts it. Git pushes to `dest`, updates `origin/main` and leaves `dev` and its reflog unchanged.

**Suggested fix:** For ambiguous multiline output, compare `get-url --push --all` with `get-url --push` without `--all`. Identical output establishes a single URL, which can be compared intact after removing its terminating newline. Preserve conservative handling of genuine multiple URLs.

I verified this correction in the temporary copy, including genuine matches in either position of a two-URL list.

I found no remaining skipped write or redirection in the changed paths.

## What I ran

- Clippy for `atrium-git` with `--all-targets -- -D warnings` passed.
- Tests with `--no-fail-fast` produced 261 distinct passes and the two expected S7 `unsafe root ancestor` failures. Both commands used `CARGO_TARGET_DIR=target`, `CARGO_BUILD_JOBS=4`, `--locked --offline`.
- Independent mutants, isolated Git URL-matching probes, the Rust reproducer and the proposed correction.
- `git diff --check` passed. The tracked worktree remains clean.

## What I only read

The requested diff, round 3 review, relevant push and test helpers, handoff and S4 requirements. I did not run macOS or Git 2.39.

**Cleanup limitation:** Automatic approval rejected deletion of `target/review-copy/`, including the explicit approval retry, with `approval request failed`. The ignored 484 MiB copy remains.
