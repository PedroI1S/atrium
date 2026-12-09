<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 1 = agent/sonnet/M1-61-gate-r2-daemon-adapters 883f5da..dec90df. 2026-12-09. -->

# M1-61 review, round 1 (Codex)
## Verdict
**request changes**

The explicitly listed fixes work, and all 33 targeted tests passed. However, additional systemd user paths still permit changes to daemon startup outside `atrium-self` protection. One source comment also contradicts the updated behavior.

## Findings
### 1. Major — Additional systemd startup paths remain unprotected
- **Where:** [lib.rs:864](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-daemon/src/lib.rs:864), `systemd_user_paths`.
- **Problem:** The builder omits `$XDG_CONFIG_HOME/systemd/user.control` (and its default), `$XDG_RUNTIME_DIR/systemd/user.control`, and runtime `transient`/generator search directories. For example, `~/.config/systemd/user.control/atriumd.service.d/override.conf` can override `ExecStart` without touching any protected path. Dependency directories such as `systemd/user/atriumd.service.wants/` also allow startup dependencies to be injected. These loading mechanisms are documented in [systemd.unit(5)](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html). The existing config `default.target.wants/atriumd.service` link is protected, but equivalent data/runtime entries are omitted.
- **Fix:** Cover Atrium-affecting unit files, drop-ins and dependency entries across applicable user-writable search locations, before the daemon folder. Add FullAccess regression cases and retain ordinary-approval rememberability tests.

### 2. Nit — Inspector documentation describes the old behavior
- **Where:** [settings.rs:80](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-agents/src/codex/settings.rs:80).
- **Problem:** The comment says `rules/` and `plugins/` are read only from the cwd’s `.codex`; the implementation now inspects every project layer.
- **Fix:** Update the comment to describe the expanded inspection.

## Checked and fine

- All finding-9 paths explicitly named in the brief are covered, including configured/default locations, and precede the daemon folder.
- Codex unreadable hooks and directory-entry errors fail closed. Deduplication and ancestor-layer inspection are correct. The iterator seam preserves successful-entry processing and sorting.
- The demo retains redirected **Allow once** and uses a literal `touch` eligible for **Always** under current policy.
- **19 Codex settings tests and 14 service-protection tests passed** with the requested toolchain and target directory.
- Regression tests exercise the specified fixes. Old-code failures are reported in the handoff; I did not independently reproduce them. The new seam test directly checks injected entry errors.
- All changed files are within owned paths. No files were edited; no commits were made.