# M1 gate: combined findings (M1-51)

The orchestrator's merge of the two gate reviews on `dev` @ `c65f6d9a` (D-198), for the driver. Sources: `M1-gate-argon.md` (security, Gemini 4 Neon `xhigh`: **fail**) and `M1-gate-astra.md` (architecture and scope, Claude Opus 5.5: **pass with conditions**). Numbers in brackets are each review's own (N = Neon, O = Opus). Under D-120 every row is rework before sign-off unless the driver records an exception. **None of the blockers has been reproduced by a run yet**; the orchestrator checked only O1.1/N4's code by reading it.

## Blockers (security: reach Allow on a credential read or an outside-workspace delete)
| # | Finding | Setting where it reaches Allow | Area |
|---|---|---|---|
| B1 | [N1] Leading empty quotes before `~` (`''~/x`, `""~/x`) and `~''/x`: the lexer marks the `~` unquoted at index 0, so P2 and `dev` expand `$HOME`, while a real shell opens `./~/x` | `cat ''~/id_rsa` with `./~ -> ~/.ssh`: **Home, no rules**. `rm -rf ''~/proj/sub`: FullAccess or an `rm` rule | `policy/v4/lex.rs`, `model.rs` |
| B2 | [N2] `key=val` / `--flag=val` operands: values with `.` or `..` are skipped, a quoted `'~/…'` value is expanded as home, and canonical targets are dropped, so `dd of=link -> /dev/sda` misses disk-wipe | `wc --files0-from=sub/./link` (link to a key): **Home, no rules**. `dd if=…`, `dd of=…`: FullAccess or a `dd` rule | `policy/v4/evaluate.rs` `resolve_kv_hard_deny_aliases` |
| B3 | [N3] `cd` that is conditional (`\|\|`, `&&`), fails, or enters a non-traversable folder: P2 drops the previous cwd and resolves later operands only in the new one | `pwd \|\| cd sub; cat x` (x links to a key): FullAccess, or Home with a `cd` rule. Same for `rm -rf victim/dir` | `policy/v4/paths/command.rs` |

## Majors
| # | Finding | Area |
|---|---|---|
| M1 | [N4 = O1.1, security] The launchd plist, the systemd unit and its wants link, and the app binary/bundle aren't in `protected_paths`, so an approved write (or any write in FullAccess) can replace what starts as `atriumd` at login | `atrium-daemon/src/lib.rs:698`, `atrium-host` lifecycle |
| M2 | [N6] Codex `hooks.json` with an unrecognised shape counts as inspected with no ExternalHooks downgrade; `/etc/codex/hooks.json` isn't checked; enforcement isn't refreshed between turns | `atrium-agents/src/codex/settings.rs`, `adapter.rs` |
| M3 | [N7] Codex puts MCP server `env` and `args` (possible credentials) on its command line, readable through `ps`. M1 launches no MCP servers yet | `codex/adapter.rs` `append_mcp_overrides` |
| M4 | [O2.1] Release daemons refuse the app (no compiled-in identity), with no decision deferring it; a code comment says the opposite | `atrium-daemon/src/main.rs`, `server.rs:154`, `bridge.rs:311` |
| M5 | [O3.1] No recorded live chat through the app with the real Claude Code and Codex (owed since D-072) | a run |
| M6 | [O4.1] Linux §14 evidence predates rev 4 and batching; Linux TTI never measured under D-111; no macOS pop-out number; the "reported" rows never reported | runs, `startup_bench.py` |

## Minors and nits
| # | Finding |
|---|---|
| m1 | [N5] No total-byte cap on `Paths` lists or a command's `cwd`, so oversize input Asks instead of Denying "too large" |
| m2 | [N8] Claude: `~/.claude/settings.local.json` skipped for Home threads (cwd = home), so its hooks don't downgrade enforcement; unreadable managed settings ignored |
| m3 | [N9] Claude's temp MCP folder is created with `recursive(true)` in the shared temp dir |
| m4 | [N10] `Ledger::answer` accepts an approval's request id (fails closed, but mixes request types) |
| m5 | [N11] Pre-`Hello` connection slots and unbounded refusal tasks: a same-user process can starve the app's connection |
| m6 | [N12] Settings → Security should also list best-effort export redaction and the agent's own hooks/rules running outside the gate |
| m7 | [O2.2] `unsafe` in the daemon (`set_var("PATH")`) and in `upgrade.rs` tests, outside the crates the contract allows |
| m8 | [O2.3] Synthetic threads are stored and exported as Claude |
| m9 | [O2.4] An expired Claude login shows only "provider error" |
| m10 | [O3.2] Codex X1/X3 leftovers have no decision; `m1-must-fix.md` X1 contradicts itself |
| m11 | [O3.3] `live_check.py` and `chat_check.py` not re-run since mid-November |
| m12 | [O3.4] Linux tray never verified (KDE) |
| m13 | [O4.2] Bench scripts: macOS streaming verdict, the no-frames crash, Linux TTI still called a goal, 150 MB used on Linux, no load check |
| m14 | [O5.1] `m1-must-fix.md` rows stale (S5, S7, S8, S11, K6, K8, K10, R1–R3, N11, X1, X3) |
| m15 | [O5.2] Wall-clock test bounds and the D-171 supervise tests have no owner |
| m16 | [O5.3] M1-47's three change requests aren't logged (CR-23 to CR-25) |
| m17 | [O5.4] `spikes/` is still in the tree; contract §2 says delete it at the gate |
| n1 | [O2.5] PLAN §3.3 says Codex Home uses `on-request`; the code and contract use `untrusted` |
| n2 | [O4.3] MiB and MB mixed in the bench reports |
| n3 | [O5.5] `scripts/doctor`'s hooks check fails in worker worktrees |

## Notes for M2 (not findings)
See `M1-gate-astra.md` "Notes for M2": folder and worktree locations, several process records per thread, client stream frames for the terminal, new migrations once real data exists, the app authenticating the daemon, a stable Atrium install outside the build folder, Codex `untrusted` going away, preset semantics, core's dependency on agents, the policy code's size.
