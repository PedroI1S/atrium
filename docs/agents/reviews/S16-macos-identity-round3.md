# S16-macos-identity review (round 3)

- **Verdict:** approve
- **Range reviewed:** `469847dc..b252b559` (commit `b252b559`, branch `agent/opus/S16-macos-identity`, issue #7)
- **Reviewer:** Gemini 4 Neon `high`, read-only

## Round 2 findings status

1. **Closed (Major — third `atriumd` rule required everywhere and 7f measured):** Rule 3 (descriptors 0–2 that are sockets or closed become `/dev/null`, and every other inherited socket is closed first in `main` on macOS) is now consistently required before `MACOS_DAEMON_CHECK` becomes `true` across the Verdict, comparison table (row 4 recommended), replacement contract text item 6, "What stays open", and handoff. Gap 7f is empirically measured across `write`, `read` (`EAGAIN`, 0 bytes), `poll` (0 bytes), `select`, and `open`: `write`, `read`, and `poll` each update `LOCAL_PEERTOKEN` without Rule 3 (7f), `open` and `select` do not, and Rule 3 closes all of them with `EBADF` (7g).
2. **Closed (Minor — copy-ready contract text):** Item 2 explicitly orders `MSG_PEEK | MSG_DONTWAIT` before `proc_pidfdinfo` and explains why (backed by the new 9b descriptor-only subcase). Item 3 gates both `impl VerifiedDaemon` and `pub enum BeforeHello` under `#[cfg(target_os = "macos")]`. Item 7 adds Test rows for all three `atriumd` rules alongside M2S1-18's rows. Every target line reference was verified exact against `docs/contracts/m2-stage1.md` (`818`, `830`, `329–335`, `827`, `1138`, `852–864` / `860`, `337` / `811–813`).
3. **Closed (Minor — spike prototype edge cases):** `drop_inherited_sockets()` (`spikes/s16-macos-identity/src/bin/peer.rs:457-501`) duplicates `/dev/null` above fd 2 via `F_DUPFD_CLOEXEC`, drops the initial fd, and `dup2`s onto any fd in `0..=2` that is closed or a socket—verified in `bare` mode with fds 0 and 1 closed and fd 2 a socket (all three end on `/dev/null`, fd 20 closed). `own_sockets()` (`spikes/s16-macos-identity/src/mac.rs:503-535`) queries `PROC_PIDLISTFDS` with a null buffer first and grows dynamically in a loop until `count < list.len()`, verified past 5,000 open descriptors.

## Findings

None.

## Specific checks

- **Agreement across report, contract text, Test rows, and handoff:** All four agree without contradiction on the verdict, Step 7's three ordered checks, all three required `atriumd` rules before `MACOS_DAEMON_CHECK = true`, `own_install()`, and every case/fact/gap count (66 cases, 67 facts, 10 gaps, 0 unexpected).
- **"What stays open" honesty and the `DYLD_PRINT_TO_FILE` / hardened-runtime question:**
  - The section is honest and precise: it scopes 7f to an `atriumd` without Rule 3, states that `DYLD_PRINT_TO_FILE` was measured only with an ordinary file (not as a full attack) and did not fire under the hardened runtime, and lists library injection, post-handshake fd leaks, socket squatting DoS, and same-user root rewriting without overclaiming.
  - **Does `DYLD_PRINT_TO_FILE` require the contract to mandate the hardened runtime before `MACOS_DAEMON_CHECK` becomes `true`? No.** Without the hardened runtime (`CS_RUNTIME`), a same-user attacker who controls `atriumd`'s environment can already inject arbitrary code directly into `atriumd` via `DYLD_INSERT_LIBRARIES` ("Code put into `atriumd` itself"), which is strictly stronger than `DYLD_PRINT_TO_FILE` and defeats any external check. Moreover, S16's stated threat model (`docs/contracts/m2-stage1.md:836`) already excludes an active same-user attacker who can rewrite or ad-hoc re-sign user-owned binaries inside the install root, and development builds run with linker ad-hoc signatures (no `CS_RUNTIME`). Gating `MACOS_DAEMON_CHECK = true` on the hardened runtime is therefore unnecessary here (keeping it documented under "What stays open" is the right call; signing stable builds with `--options runtime` remains an optional future defense-in-depth improvement for S17 since 1e proves S16 accepts it).
- **No remaining bypass in claimed-closed cases:** Verified 6e, 7a–7e, 7f+Rule 3 (7g), pre-`main` stderr (`OBJC_HELP=1`), and 9a–9e. With `MSG_PEEK` before `proc_pidfdinfo`, equal `LOCAL_PEERTOKEN` after the reply, and Rule 3 closing inherited sockets `> 2` and replacing socket/closed `0..=2` with `/dev/null`, no bypass remains in any case the report claims to close.
- **Safety and hygiene:** Only owned paths changed; `git status --short` clean; no `/tmp/s16-*` folders or spike processes left behind; no personal paths, usernames, or machine identifiers in any file.

## What was run

All run locally on macOS in the worktree (read-only):
- `cargo fmt --manifest-path spikes/s16-macos-identity/Cargo.toml --check`: pass.
- `cargo clippy --manifest-path spikes/s16-macos-identity/Cargo.toml --all-targets --locked -- -D warnings`: pass.
- `./spikes/s16-macos-identity/run.sh`: exit 0 — 66 cases and 67 facts, 10 expected gaps, 0 unexpected; 5 of 5 real pid reuses in 196,887 starts / 217 s.
- Verified every contract line reference against `docs/contracts/m2-stage1.md`.
- Verified `git status --short` clean and no `/tmp/s16-*` directories left after the run.

## What could not be checked

- macOS 14.2 or any macOS version other than 27.0.1, Intel Macs / Intel builds, foreign-owned files (needs root), Developer ID / notarized signatures, or the real `atriumd` / app binaries.
- `kevent` socket-token update (checked from XNU source only), a full attack with a paused process between `exec` and `main`, `DYLD_PRINT_TO_FILE` pointed at `/dev/fd/20` in a full attack, or library injection (`DYLD_INSERT_LIBRARIES`).
- Root workspace build/tests (excluded by brief).
