# M2S1-02-git review, round 5

Codex Sol 6.1, independent review of 9533a2ef, 2026-12-15.

**REQUEST CHANGES — 2 Major findings remain.**

Reviewed `9533a2ef` relative to `28e5ecb7`, including the brief, latest handoff, complete round-4 review, CR-39, D-255, and specified frozen contract sections. No tracked edits, repository Git writes, or PR actions were made.

1. **Major — replacement attribution still accepts another operation’s commit.**
   **Location:** `crates/atrium-git/src/commit.rs:507–539`.

   Independently reproduced both acceptance paths:

   - After the requested commit completed, a separate Git operation restored `initial` to its previous content, staged `other`, and amended with message `foreign`. Atrium returned `Ok(foreign_hash)`. That commit changed **only `other`**, containing none of the requested change. The `commit (amend):` reflog entry establishes an amendment, not its operation of origin.
   - With reflogs disabled, a soft reset followed by a separate commit with the same tree and author headers also returned `Ok(foreign_hash)`. The author timestamp was fixed for deterministic reproduction.

   **Correction:** require evidence tying the replacement to this operation or its hook lineage; return `Unknown` when that attribution cannot be proved. Reflog subjects and matching tree/author headers alone are insufficient. Add both regressions while retaining legitimate hook-amendment coverage. This leaves round-4 finding 1 open under S5.

2. **Major — missing-filter detection silently hides readable files with a relative PATH.**
   **Locations:** `crates/atrium-git/src/snapshot.rs:369–372`, `:586–589`.

   Independently reproduced with `PATH=hooks/bin:/usr/bin:/bin`, an executable `hooks/bin/mixedfilter`, and a required filter that rejects `bad.dat` but accepts `zz-good.dat`.

   Executable detection resolves relative PATH entries against Atrium’s working directory, while Git runs the filter from the repository. Atrium consequently treats the installed filter as missing and abandons its group.

   **Observed:** `zz-good.dat` reported `+0 −0`, zero hunks, and `truncated: false`. Ordinary Git successfully staged it; changing only PATH to its absolute equivalent produced `+1`.

   **Correction:** resolve relative and empty PATH entries against `wt`, matching the subprocess environment. Abandon a group only when absence is established; otherwise retain retries or return an explicit error. Add summary and hunk regressions. Round-4 finding 2 remains open through this new path.

Disposition of all six previous findings:

| Round-4 finding | Result |
|---|---|
| 1. Replacement attribution | Open: finding 1 above |
| 2. Mixed-filter results | Original retry-budget cases pass; finding 2 above remains |
| 3. Output draining | Fixed in exercised deadline/cancellation cases |
| 4. Git 2.39 object-availability test | Replacement inspected; current-Git test passes |
| 5. Filesystem portability | Capability checks and retained decoding/valid-name coverage inspected; Linux cases pass |
| 6. Ancestor skip / hooks | Fixed; `a_hooks_path` passes, with merge coverage retained |

**Verification run:** Linux, Git **2.56.1**, Rust **1.99.1**, four build jobs, worktree-local target.

- `cargo test --locked --offline -p atrium-git`: **211 passed, 0 failed, 0 ignored**.
- Offline locked clippy with `--all-targets -- -D warnings`: passed.
- `cargo fmt --all -- --check`: passed.
- Independent isolated probes reproduced both findings. Additional probes preserved successful commits and authoritative hook failures during output-drain cancellation/deadline expiry.

Legitimate amendment controls pass in the suite. A separate control combining disabled reflogs with a hook amendment adding a file returned `Unknown`; it did not establish attribution.

Inspection and executed coverage of the remaining task requirements and S3/S4/S6/S7/S9/S13/S14/S18 revealed no additional runtime findings. **Native macOS and actual Git 2.39.5 were not run by this reviewer.** The macOS supervisor failure tracked under **#35/#4** is excluded from these Git findings.
Orchestrator verification on Linux. All 211 top-level tests also passed with Git 2.39.5. Both findings still require correction.
