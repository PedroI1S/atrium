<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 2 = agent/sonnet/M1-61-gate-r2-daemon-adapters dec90df..10cbc57. 2026-12-09. -->

# M1-61 review, round 2 (Codex)
## Verdict
**request changes**

The added locations fix the concrete round 1 examples, and all 16 service-protection tests pass. However, the protection remains incomplete: user-manager search paths can include writable directories omitted here, and `.upholds/` permits another dependency injection route.

## Findings
### 1. Major — User-manager search paths remain unprotected
- **Where / Problem / Fix:** [lib.rs:863](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-daemon/src/lib.rs:863). Excluding `$XDG_CONFIG_DIRS`/`$XDG_DATA_DIRS` is unsound. For example, with the user manager’s `XDG_CONFIG_DIRS=/home/user/extra`, writing `extra/systemd/user/atriumd.service.d/override.conf` can change `ExecStart` outside this protected set. The daemon need not inherit that variable. Systemd also supports changing its search path through `SYSTEMD_UNIT_PATH`; its documented paths are defaults, not an exhaustive fixed list. Resolve the actual user-manager search paths and protect Atrium-affecting entries there; add regression coverage where manager and daemon environments differ. See [systemd’s load-path documentation](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html#Unit%20File%20Load%20Path).

### 2. Major — `.upholds/` dependency injection remains possible
- **Where / Problem / Fix:** [lib.rs:894](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-daemon/src/lib.rs:894). The dependency list covers `.wants/` and `.requires/`, but omits `atriumd.service.upholds/`. A same-user write can place a symlink to an attacker-controlled service there, causing systemd to start and keep that service running while `atriumd` is active. Systemd documents these directories as establishing `Upholds=` dependencies. Protect this tree in every applicable search location and add FullAccess regression coverage. See [systemd’s installation dependency documentation](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html#WantedBy=).

## Round 1 findings
1. **Partially fixed:** config/runtime `user.control`, transient/generator locations, `.wants/`, `.requires/`, and data/runtime enablement links are covered; findings above remain.
2. **Fixed:** [settings.rs:80](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-agents/src/codex/settings.rs:80) now describes inspection across project layers.

## Checked and fine
- New service paths precede the app and daemon; final path deduplication remains intact.
- Listing uses a directory cache, avoiding repeated listing charges for sibling protected entries.
- Ordinary approvals remain rememberable, including beside a 17,000-entry daemon folder.
- All **16 service-protection tests passed** with the requested toolchain and target directory.
- No additional issues found in the documentation change.
- No files edited or commits made.