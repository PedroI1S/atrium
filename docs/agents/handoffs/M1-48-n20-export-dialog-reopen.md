# M1-48 handoff: the export dialog reopens where the user was, and says why (N20)

Worker: Claude Sonnet 5.5 · Branch `agent/sonnet/M1-48-n20-export-dialog-reopen`

I ran only `cargo fmt --all` and `cargo check --workspace --tests` (clean, no warnings, Linux). I ran no tests, no `pnpm`, no app (D-123). The TypeScript was checked by reading against the existing types and `tsconfig` (`strict`, `noUncheckedIndexedAccess`).

## What changed

### Both platforms (Rust, `app/src-tauri/src/save.rs`, `lib.rs`)
- `ask_save_path(title, name, folder?)` takes an optional starting folder. `start_folder` uses it when it is an existing absolute folder, otherwise the home folder, otherwise `None` (the platform's own default). It never falls back to the process's working directory.
- `SavePick` has two new fields, `folder` and `name` (both `Option<String>`, from the picked path), next to `path` and `exists`.
- New command `free_save_name(folder, name)`, registered in `invoke_handler` next to `ask_save_path` (a small addition in `lib.rs`; the brief's "its own seam" needed a way to ask the filesystem). It calls `free_name`:
  - `name` itself when nothing is at it;
  - otherwise `stem (2).ext`, `stem (3).ext`, … (the first free number; the extension is kept);
  - an existing ` (n)` on the stem is replaced, not stacked (`a (2).md` → `a (3).md`);
  - "taken" means anything at the path, a dangling symlink included: only "not found" is free. That matches the daemon's `create_new`.
  - It stops after 10 000 tries and returns `name` (the pick is still refused by the app and the daemon).

### Linux (`run_dialog`, `gtk::FileChooserNative`)
- `dialog.set_current_folder(folder)` is called before `set_current_name`, when a start folder exists. Checked in the gtk 0.18.2 source: `set_current_folder(&self, impl AsRef<Path>) -> bool`. Compiled here.

### macOS (`run_dialog`, `NSSavePanel`)
- When a start folder exists: `NSURL::fileURLWithPath_isDirectory(&NSString, true)`, then `panel.setDirectoryURL(Some(&url))`, before `setNameFieldStringValue`.
- **Not compiled.** Read against objc2-app-kit 0.3.2 (`setDirectoryURL: Option<&NSURL>`, no extra feature beyond `NSSavePanel`, which already turns on `objc2-foundation/NSURL`) and objc2-foundation 0.3.2 (`fileURLWithPath_isDirectory(path: &NSString, is_dir: bool) -> Retained<NSURL>`, needs `NSString`, already on). `Cargo.toml` is unchanged. The first thing Pedro's Mac build should do is `cargo check -p atrium-app` there. The macOS `SAVE_MESSAGE` line is unchanged.

### The app (TypeScript)
- `app/src/platform.ts`: `SavePick` gains `folder` and `name`. `askSavePath(title, name, folder = null)` passes `folder`. New `freeSaveName(folder, name)` calls `free_save_name`. In harness runs (`setSaveDirOverride`) the dialog is still bypassed (`folder` is the override folder) and `freeSaveName` returns `name`.
- `app/src/chat/thread-actions.ts`:
  - `pickNewPath(dialog, title, name, folder, notify)` now takes a `SaveDialog` (`ask` and `freeName`, both injectable) and returns the `SavePick` (not just the path).
  - After a taken pick it reopens in **that pick's folder**, suggesting `freeName(folder, pick.name)`, with the title `…: pick a new name` kept. If `freeName` throws, or the pick has no folder, the previous name is used.
  - **No toast while a dialog is open.** `notify(NOT_EXPORTED_TEXT)` ("Nothing was exported: that file already exists.") is called only after the last dialog has closed, and only when the user cancelled after a refusal or `MAX_ASKS` (5) was used up. A cancel at the first dialog is silent. After a refusal followed by a save, nothing is said from here; `exportThread`'s own "Exported … to …" toast is the answer.
  - `exportThread` remembers the folder of the last **successful** export (`lastExportFolder`, in memory, this app session) and starts the next dialog there. The first one starts in the home folder (the Rust side).
  - `EXISTS_TEXT` and `exportFailureText` are unchanged: a daemon refusal after the dialog (a file that appeared in between) still shows the old text, which the m1 demo's step 9b checks.
- `app/src/m1-demo.ts`: **not changed.** Step 9b still sees `Couldn't export the chat: ${EXISTS_TEXT}`, because the demo's bypass returns `exists: false` and the daemon is what refuses the second export.

## Tests added

Rust (`save.rs`, temp folders only):
- `a_save_pick_carries_its_folder_and_name`: the fields, the JSON keys `folder`/`name`, and `null` for a bare path.
- `a_free_name_is_kept_as_it_is`
- `a_taken_name_gets_the_next_number_and_keeps_its_extension`: `(2)`, `(3)`, the first gap, no stacking.
- `free_names_handle_odd_names`: no extension, dotfile, `a.tar.gz`, a name that is only `(2).md`, non-ASCII.
- `a_folder_or_a_dangling_link_counts_as_taken` (the symlink half is `cfg(unix)`).
- `free_save_name_is_free_name_for_a_folder_string`
- `the_dialog_starts_in_the_given_folder_else_home_never_the_working_directory`: given folder, no/missing/relative/file/empty folder → home, nothing → `None`.

The existing `a_save_pick_says_whether_something_is_already_there` still applies, unchanged.

TypeScript (`app/src/chat/thread-actions.test.ts`, the old "export never over an existing file" block rewritten on a scripted `SaveDialog`):
- starts in the given folder with the suggested name, and says nothing on success;
- asks with `folder = null` when there is no last folder;
- a taken pick reopens in the refused pick's folder with the free name and the `pick a new name` title, and no note after the final save;
- repeated refusals: each suggestion comes from the refused pick's folder and name, so taken names are skipped (the Rust tests cover the skipping itself);
- falls back to the picked name when `freeName` throws, and when the pick has no folder;
- cancel after a refusal: the note comes only after the last dialog has closed (event order checked);
- cancel at the first dialog is silent;
- `MAX_ASKS`: 10 taken picks → 5 dialogs, one note;
- `exportFailureText` unchanged.

## For the verification task
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --no-fail-fast` (the `save::tests` module).
- In `app/`: `pnpm typecheck`, `pnpm test` (`src/chat/thread-actions.test.ts`), `pnpm build`; the m1 demo should still be 27/27.
- Watch the replace callback in the test's default `freeName` fake (`name.replace(/( \(\d+\))?\.md$/, …)`) under the typechecker.

## rodrigo's manual re-check (Linux, KDE)
Run on the host; fish syntax.

1. In `~/Downloads` keep a file `teste manual.md` and note its mtime: `stat -c '%y' ~/Downloads/teste\ manual.md`.
2. `cd ~/atrium/app; pnpm tauri dev` (any cwd is fine now: the dialog must not open in `app/src-tauri`).
3. Open a chat, thread menu, Export as Markdown.
   - **Expected:** the first dialog opens in your **home folder** (nothing was exported yet in this session), not `app/src-tauri`.
4. Go to `~/Downloads`, pick `teste manual.md`, Save.
   - **Expected:** no export; the dialog reopens **in `~/Downloads`**, the name field says `teste manual (2).md`, and the title ends with `: pick a new name` (if KDE shows the title).
5. Press Cancel.
   - **Expected:** after the dialog closes, the toast "Nothing was exported: that file already exists." appears. `teste manual.md` has the same mtime as before.
6. Repeat 3 and 4, then Save with the suggested name.
   - **Expected:** the toast "Exported … to ~/Downloads/teste manual (2).md"; the file is mode `0600` (`stat -c '%a' ~/Downloads/teste\ manual\ \(2\).md`); no "exists" text.
7. Export again.
   - **Expected:** the dialog opens in `~/Downloads` (the last successful export's folder).
8. Also repeat the plain Cancel and plain Save checks from D-140.

Pedro's Mac (once): `cargo check -p atrium-app`, then repeat steps 3–7 with the save panel. It should open in the home folder (or the last export's folder), and reopen in the refused folder with the `(2)` name and the "never replaces a file" message.

## Not done / notes
- macOS compile, as above.
- The folder is remembered only in memory (not in the settings file): the first export of each app session starts in the home folder. The brief said "this app session".
- On KDE the portal may ignore `set_current_folder` in odd cases (the file chooser portal takes the folder from the request); I could only check that the call compiles. Step 4 is the test of that. If the folder is ignored, the fallback is to pass the folder inside the suggested name's path (`set_filename` with a full path); I didn't do it, since the brief asked for `set_current_folder`.
