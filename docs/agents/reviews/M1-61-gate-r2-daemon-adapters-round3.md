<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 3 = agent/sonnet/M1-61-gate-r2-daemon-adapters 10cbc57..ed29449. 2026-12-09. -->

# M1-61 review, round 3 (Codex)
## Verdict
**request changes**

The `.upholds/` fix is complete, but the startup command does not retrieve the running manager’s paths. It also introduces executable substitution through `PATH` and an unbounded stdout wait. All 19 service-protection tests and six tests matching `unit_paths` passed, but they do not cover these failures.

## Findings
### 1. Major — Startup command does not query the manager
- **Where / Problem / Fix:** [lifecycle.rs:560](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:560). `systemd-analyze --user unit-paths` computes paths locally; it does not communicate with the running manager. Consequently, manager-only `XDG_CONFIG_DIRS` or `SYSTEMD_UNIT_PATH` locations remain unprotected. It can also succeed without a user manager, so absence does not necessarily trigger the logged fallback. Retrieve the manager’s actual `UnitPath` through D-Bus or `systemctl --user show -p UnitPath --value`, with appropriate parsing and bounds, and test differing manager/daemon environments. See [systemd’s documentation](https://www.freedesktop.org/software/systemd/man/latest/systemd-analyze.html#systemd-analyze%20unit-paths).

### 2. Major — Writable PATH entries allow startup executable substitution
- **Where / Problem / Fix:** [lifecycle.rs:562](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:562). The bare executable name uses the daemon’s inherited `PATH`. If a writable directory precedes the system directory, planting `systemd-analyze` there executes attacker-controlled code at daemon startup and lets it forge the protected-path list. Use a trusted absolute executable path, or query D-Bus directly; add coverage for a fake executable earlier in `PATH`.

### 3. Major — Timeout does not bound stdout collection
- **Where / Problem / Fix:** [lifecycle.rs:595](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:595) and [lifecycle.rs:610](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:610). The deadline only covers waiting for the direct child. A substituted command containing `sleep 30 & exit 0` exits immediately while its descendant holds stdout open; `reader.join()` then blocks beyond two seconds. On timeout, the reader is detached and descendants are not stopped. Apply one deadline to process completion and stdout collection, clean up descendants/readers, and ensure error paths reap the child. Add a regression where the parent exits but a descendant retains stdout.

## Round 2 findings
1. **Partially fixed:** daemon-environment XDG directories are added, but manager-only search paths remain uncovered; finding 1 above.
2. **Fixed:** `atriumd.service.upholds/` is protected in every enumerated unit directory, with passing FullAccess coverage.

## Checked and fine
- Extra service paths precede the app and daemon; final deduplication and directory-listing caching remain intact.
- Listing-budget and rememberable ordinary-approval regressions pass; no additional concrete regression found there.
- Output collection caps retained bytes at 64 KiB; parsing retains at most 64 absolute paths of at most 4096 bytes.
- Command failure logs and retains defaults. The tested direct-child timeout kills and reaps that child.
- Shared daemon rig and recovery setup use fake runners; one host test invokes the real command.
- No files edited or commits made.