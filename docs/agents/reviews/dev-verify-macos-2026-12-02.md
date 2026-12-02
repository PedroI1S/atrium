# `dev` on macOS: final M1 verification, 2026-12-02

Orchestrator (Opus 5.5), Pedro's shift, on Pedro's Mac (Darwin arm64). `dev` @ `d3864400`: rodrigo's last code (`0492247`, D-193) plus docs only. This answers item 1 of rodrigo's session log `## Next` (`sessions/2026-12-02-1.md`): most of P5 rounds 3–14 and M1-45 to M1-50 had only been built on Linux.

## Definition of done (D-123: one run, one build folder)
| Step | Result | Time |
|---|---|---|
| `cargo fmt --all --check` | ✅ | 2 s |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ | 40 s |
| `scripts/check-protocol-ts` | ✅ | 5 s |
| `cargo test --workspace --no-fail-fast` | ✅ **1193 passed, 0 failed, 1 ignored** | 522 s |
| `app/`: `pnpm typecheck` | ✅ | 1 s |
| `app/`: `pnpm test` | ✅ 383/383 | 3 s |
| `app/`: `pnpm build` | ✅ | 4 s |

The clippy and test runs build `app/src-tauri` for macOS, so M1-48's macOS save panel (`save.rs`, `setDirectoryURL`) now compiles and passes clippy. Its manual dialog check (D-140 steps) is still Pedro's.

## N19 (M1-45) on macOS, where it first flaked
- `supervise::terminate_blocking_kills_a_leader_that_left_its_group --exact`: **300/300**.
- The whole `supervise` binary with `--test-threads=16`: **100/100**.

## M1 demo
`python3 app/scripts/m1_demo.py` on the desktop session: **27/27 passed** (steps 1–13 plus 6b, 7d, 8b, 9c, 9d).

## Still owed for the M1 gate
- Pedro: M1-48's save panel by hand on macOS (Cancel; Save; pick an existing file → reopens in the same folder with `name (2).md`, and the toast names the taken file).
- Pedro: the macOS benches.
- The gate review (PLAN §8: Argon + Astra), which needs a brief, then Pedro's sign-off.
