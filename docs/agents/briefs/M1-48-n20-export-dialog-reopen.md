# M1-48-n20-export-dialog-reopen: the export dialog reopens where the user was, and says why (N20)

Model: Claude Sonnet 5.5, as a Claude Code subagent on rodrigo's plan · Reviewer: Codex GPT-6.1 Sol `high`, read-only (D-124)
Go: rodrigo, 2026-12-02 ("Fix now", D-191) · Branch: `agent/sonnet/M1-48-n20-export-dialog-reopen`, cut from `dev` · Worktree: `../atrium-wt/M1-48-n20-export-dialog-reopen`

## The issue (N20 in `docs/agents/m1-must-fix.md`)
rodrigo ran the manual Linux save-dialog check (D-140) with `pnpm tauri dev` on KDE. Cancel and Save were right. When he picked an existing file (`~/Downloads/teste manual.md`), the file was correctly never replaced, but two things went wrong:
1. **The wrong folder.** The dialog reopened in `~/atrium/app/src-tauri`, the process's cwd, not in `~/Downloads`. `app/src-tauri/src/save.rs` `run_dialog` (Linux, `gtk::FileChooserNative`) sets only `set_current_name`, never a folder. The macOS `NSSavePanel` branch has the same gap.
2. **No visible reason.** `pickNewPath` (`app/src/chat/thread-actions.ts`) shows `EXISTS_TEXT` as a toast, which sits behind the modal dialog. It also changes only the dialog's title (`…: pick a new name`), and the KDE portal may not show that title.

## Goal
- **The folder.** `ask_save_path` takes an optional starting folder. The first ask starts in a sensible folder: the folder of the last successful export in this app session if there is one, otherwise the user's home folder (never the process cwd). After a taken name, the dialog reopens **in the folder of the refused pick**. On Linux use `set_current_folder`; on macOS use `setDirectoryURL`. Keep the existing per-platform structure.
- **The reason, visible while the dialog is open.** After a taken name, the reopened dialog suggests a **free name** in that folder (`name (2).md`, then `(3)`, and so on; the extension is kept). The app checks which name is free; the daemon still refuses a taken path, so the promise doesn't depend on this check. Keep the title change too. Show the toast **after** the dialog closes, not while it is open: when the user finally saves, the success toast is enough; when they cancel after a refusal, a short note that nothing was exported. Wording follows the app's style: plain, short.
- **Unchanged:**
  - an export never replaces a file;
  - Cancel is silent;
  - `MAX_ASKS` still bounds the loop;
  - `0600` files;
  - the daemon is the only writer.
- **Linux and macOS both compile.** Gate the platform code with `cfg`. You can only check Linux here; read the `objc2` API for the macOS branch carefully, and say in the handoff that it wasn't compiled.

## Tests
- **TypeScript (`thread-actions.test.ts`):**
  - a taken pick reopens with the refused pick's folder and a free suggested name;
  - the suggestion skips names that are also taken;
  - cancel after a refusal shows the short note;
  - success shows no "exists" text;
  - `MAX_ASKS` still holds.
  - Use the existing injectable `ask`/`notify` seams; give the free-name check its own injectable seam.
- **Rust (`save.rs` tests):** the free-name helper, if it lives in Rust, and `SavePick` serialization. Tests that touch the filesystem use a temp folder.
- The m1 demo (`app/src/m1-demo.ts`, step 9b) bypasses the dialog in bench mode. Keep it passing, and update its expectation only if the wording it checks changes.

## Owned paths
- `app/src-tauri/src/save.rs`, the `ask_save_path` command in `app/src-tauri/src/lib.rs`, `app/src/platform.ts` (`askSavePath`), and `app/src/chat/thread-actions.ts` with its test.
- `app/src/m1-demo.ts`, only if a checked string changes.
- The handoff `docs/agents/handoffs/M1-48-n20-export-dialog-reopen.md`.

## Rules
- Follow the worker rules in `docs/agents/README.md`. Under D-123, run only `cargo fmt --all` and `cargo check --workspace --tests`. No `cargo test` and no `pnpm`: the orchestrator runs the app's typecheck and tests, and asks rodrigo to repeat the manual check.
- Never put test data in shell heredocs. Commit in small steps. Never push, merge or switch branches.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy, `cargo test --workspace --no-fail-fast`, and the app's `pnpm typecheck`, `pnpm test` and `pnpm build` clean; the m1 demo still 27/27.
- [ ] rodrigo repeats the existing-file step on Linux: the dialog reopens in the same folder with a free name.
- [ ] Codex review: approve with no findings (D-120).
