//! What the webview can't do by itself for the M1 UI (M1-23): the native
//! save dialog behind "Export…", and the read-only safety lists Settings
//! shows. The daemon still writes the export file (`ExportThread`, contract
//! §13): this module only asks the user where.

use std::path::{Path, PathBuf};

use atrium_protocol::policy::HARD_DENY_DEFAULTS;
use serde::Serialize;
use tauri::AppHandle;

/// One entry of the hard-deny list, as Settings shows it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HardDeny {
    pub id: &'static str,
    pub description: &'static str,
}

/// What Settings → Security lists, read-only.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetyInfo {
    /// `HARD_DENY_DEFAULTS` (D-050), in list order.
    pub hard_deny: Vec<HardDeny>,
    /// The home folder, so the rules editor can write `~/…` globs as the
    /// absolute paths the policy engine matches.
    pub home: Option<String>,
}

pub fn safety_info() -> SafetyInfo {
    SafetyInfo {
        hard_deny: HARD_DENY_DEFAULTS
            .iter()
            .map(|d| HardDeny {
                id: d.id,
                description: d.description,
            })
            .collect(),
        home: std::env::home_dir()
            .filter(|home| !home.as_os_str().is_empty())
            .map(|home| home.to_string_lossy().into_owned()),
    }
}

/// The file the user picked in the save dialog.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SavePick {
    pub path: String,
    /// Something is already there. The daemon writes an export only as a new
    /// file (contract §13), so the app asks again rather than letting the
    /// export fail after the dialog's own "Replace?" (M1-23 round 2, minor 5).
    pub exists: bool,
    /// The folder of `path`: where the dialog reopens after a taken name, and
    /// where the next export starts (N20).
    pub folder: Option<String>,
    /// The file name in `path`, so the app can suggest a free one (N20).
    pub name: Option<String>,
}

impl SavePick {
    fn at(path: String) -> Self {
        let exists = std::fs::symlink_metadata(&path).is_ok();
        let parsed = Path::new(&path);
        let folder = parsed
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .map(|folder| folder.to_string_lossy().into_owned());
        let name = parsed
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        Self {
            path,
            exists,
            folder,
            name,
        }
    }
}

/// The highest " (n)" number `free_name` tries before it reports failure.
const MAX_FREE_NAME_NUMBER: u32 = 10_000;

/// The longest file name, in bytes, that Linux and macOS file systems take
/// (`NAME_MAX`). A candidate is cut to fit, never refused for its length.
const MAX_NAME_BYTES: usize = 255;

/// Whether anything (a file, a folder, a dangling symlink) is at `path`.
/// Only "not found" is free: the daemon's `create_new` refuses all the rest.
/// Any other failure to look (permissions, a name too long, a broken mount)
/// is an error, never "free" and never silently "taken".
fn is_taken(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("couldn't look at {}: {error}", path.display())),
    }
}

/// `name` must be exactly one normal file name: not empty, no separators, no
/// NUL, not `.` or `..`, not absolute. (N20 review, round 1, finding 1)
fn check_file_name(name: &str) -> Result<(), String> {
    let mut parts = Path::new(name).components();
    let single = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(part)), None) if part == std::ffi::OsStr::new(name)
    );
    if name.is_empty() || name.contains(['/', '\0']) || !single {
        return Err(format!("{name:?} isn't a single file name"));
    }
    Ok(())
}

/// A name nothing is at in `folder`, as close to `name` as possible: `name`
/// itself when it is free, otherwise `stem (2).ext`, `stem (3).ext`, and so on
/// (N20). The extension is kept, and an existing " (n)" on the stem is
/// replaced rather than stacked (`a (2).md` → `a (3).md`). A long stem is cut
/// (on a character boundary) so the whole name stays within the file system's
/// limit. `Err` when `folder` isn't an existing absolute folder, `name` isn't
/// one plain file name, a probe fails for a reason other than "not found", or
/// no free number is left: never a name that is taken.
pub fn free_name(folder: &Path, name: &str) -> Result<String, String> {
    free_name_up_to(folder, name, MAX_FREE_NAME_NUMBER)
}

fn free_name_up_to(folder: &Path, name: &str, last_number: u32) -> Result<String, String> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(format!("{} isn't an existing folder", folder.display()));
    }
    check_file_name(name)?;
    if !is_taken(&folder.join(name))? {
        return Ok(name.to_string());
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let stem = without_copy_number(stem);
    for number in 2..=last_number {
        let suffix = format!(" ({number}){extension}");
        let Some(room) = MAX_NAME_BYTES.checked_sub(suffix.len()) else {
            return Err(format!("{name:?} has no room for a number"));
        };
        let candidate = format!("{}{suffix}", cut_to(stem, room));
        // A cut can leave nothing of the stem; the number alone is a poor
        // name, so that's a failure rather than a suggestion.
        if candidate.len() == suffix.len() {
            return Err(format!("{name:?} has no room for a number"));
        }
        if !is_taken(&folder.join(&candidate))? {
            return Ok(candidate);
        }
    }
    Err(format!(
        "no free name like {name:?} in {}",
        folder.display()
    ))
}

/// The longest start of `text` that is at most `max_bytes` long and ends on a
/// character boundary.
fn cut_to(text: &str, max_bytes: usize) -> &str {
    let mut end = text.len().min(max_bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `a (2)` → `a`; anything else unchanged. Never returns an empty stem.
fn without_copy_number(stem: &str) -> &str {
    if let Some(inner) = stem.strip_suffix(')')
        && let Some(open) = inner.rfind(" (")
        && open > 0
    {
        let digits = &inner[open + 2..];
        if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return &stem[..open];
        }
    }
    stem
}

/// Where the save dialog opens: `folder` when it is an existing absolute
/// folder (the last export's, or the refused pick's), otherwise the home
/// folder. Never the process's working directory, which is where GTK opens
/// when it is told nothing (N20). When neither is a usable folder it is an
/// error, so the dialog never opens without a folder.
fn start_folder(folder: Option<&str>, home: Option<PathBuf>) -> Result<PathBuf, String> {
    folder
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute() && folder.is_dir())
        .or_else(|| home.filter(|home| home.is_absolute() && home.is_dir()))
        .ok_or_else(|| {
            "no folder to open the save dialog in: neither the last export's folder nor the home folder exists"
                .to_string()
        })
}

/// `free_name` for the webview: the free name for `name` in `folder`, or why
/// there is none.
pub fn free_save_name(folder: &str, name: &str) -> Result<String, String> {
    free_name(Path::new(folder), name)
}

/// What the save dialog says under its title: an export never replaces a
/// file. macOS only: GTK's chooser has no message line.
#[cfg(target_os = "macos")]
const SAVE_MESSAGE: &str = "Atrium never replaces a file: pick a new name.";

/// Asks where to save a file named `name` (the user may change it), starting
/// in `folder` when it exists and in the home folder otherwise; an error when
/// neither does, since a dialog told nothing opens in the working directory.
/// `None` when the user cancels. Runs the platform's own dialog on the main
/// thread and waits for it.
pub async fn ask_save_path(
    app: &AppHandle,
    title: String,
    name: String,
    folder: Option<String>,
) -> Result<Option<SavePick>, String> {
    let start = start_folder(
        folder.as_deref(),
        std::env::home_dir().filter(|home| !home.as_os_str().is_empty()),
    )?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(run_dialog(&title, &name, &start));
    })
    .map_err(|error| error.to_string())?;
    receiver
        .await
        .map_err(|_| "the save dialog closed unexpectedly".to_string())?
        .map(|path| path.map(SavePick::at))
}

#[cfg(target_os = "macos")]
fn run_dialog(title: &str, name: &str, folder: &Path) -> Result<Option<String>, String> {
    use objc2_app_kit::{NSModalResponseOK, NSSavePanel};
    use objc2_foundation::{MainThreadMarker, NSString, NSURL};

    let mtm = MainThreadMarker::new()
        .ok_or_else(|| "the save dialog must open on the main thread".to_string())?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setTitle(Some(&NSString::from_str(title)));
    // NSSavePanel always asks "Replace?" for an existing file and has no
    // public switch for it: the message says up front that Atrium won't, and
    // the app asks again if the user picks one anyway.
    panel.setMessage(Some(&NSString::from_str(SAVE_MESSAGE)));
    // Without this the panel opens wherever it last was, not where the user
    // was exporting (N20). Not built on Linux: checked against objc2-app-kit
    // 0.3.2 by reading (`setDirectoryURL:` takes `Option<&NSURL>`).
    let url =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&folder.to_string_lossy()), true);
    panel.setDirectoryURL(Some(&url));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    Ok(panel
        .URL()
        .and_then(|url| url.path())
        .map(|path| path.to_string()))
}

/// GTK 3's portal-aware native chooser (M1-23 round 2, major 3): `run()`
/// shows it modally and hides it before returning, and dropping the last
/// reference frees it, so no dialog is left on screen. (A
/// `GtkFileChooserDialog` closed with `close()` after `run()` stays visible:
/// `GtkDialog`'s delete-event handler stops the close.)
#[cfg(target_os = "linux")]
fn run_dialog(title: &str, name: &str, folder: &Path) -> Result<Option<String>, String> {
    use gtk::prelude::*;

    let dialog = gtk::FileChooserNative::new(
        Some(title),
        None::<&gtk::Window>,
        gtk::FileChooserAction::Save,
        Some("_Save"),
        Some("_Cancel"),
    );
    // The app asks again for an existing file; GTK's "Replace?" would only
    // lead to a refused export.
    dialog.set_do_overwrite_confirmation(false);
    // Without a folder GTK opens in the process's working directory, which is
    // `app/src-tauri` under `pnpm tauri dev` (N20). If GTK can't take the
    // folder, don't open the dialog to fall back to that.
    if !dialog.set_current_folder(folder) {
        return Err(format!(
            "couldn't open the save dialog in {}",
            folder.display()
        ));
    }
    dialog.set_current_name(name);
    let path = if dialog.run() == gtk::ResponseType::Accept {
        dialog.filename()
    } else {
        None
    };
    Ok(path.map(|path| path.to_string_lossy().into_owned()))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn run_dialog(_title: &str, _name: &str, _folder: &Path) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_info_lists_every_hard_deny_default_in_order() {
        let info = safety_info();
        let ids: Vec<&str> = info.hard_deny.iter().map(|d| d.id).collect();
        let expected: Vec<&str> = HARD_DENY_DEFAULTS.iter().map(|d| d.id).collect();
        assert_eq!(ids, expected);
        assert!(info.hard_deny.iter().all(|d| !d.description.is_empty()));
        let json = serde_json::to_value(&info).unwrap();
        assert!(json["hardDeny"][0]["description"].is_string());
    }

    #[test]
    fn a_save_pick_says_whether_something_is_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chat.md");
        std::fs::write(&file, "x").unwrap();
        let taken = SavePick::at(file.to_string_lossy().into_owned());
        assert!(taken.exists);
        let new = SavePick::at(dir.path().join("new.md").to_string_lossy().into_owned());
        assert!(!new.exists);
        // A dangling symlink is "something": the daemon's create_new refuses it too.
        #[cfg(unix)]
        {
            let link = dir.path().join("link.md");
            std::os::unix::fs::symlink(dir.path().join("missing"), &link).unwrap();
            assert!(SavePick::at(link.to_string_lossy().into_owned()).exists);
        }
        let json = serde_json::to_value(&new).unwrap();
        assert_eq!(json["exists"], false);
        assert!(json["path"].is_string());
    }

    #[test]
    fn a_save_pick_carries_its_folder_and_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("teste manual.md");
        let pick = SavePick::at(path.to_string_lossy().into_owned());
        assert_eq!(
            pick.folder.as_deref(),
            Some(dir.path().to_string_lossy().as_ref())
        );
        assert_eq!(pick.name.as_deref(), Some("teste manual.md"));
        let json = serde_json::to_value(&pick).unwrap();
        assert_eq!(json["folder"], dir.path().to_string_lossy().as_ref());
        assert_eq!(json["name"], "teste manual.md");
        // A path with no folder part has no folder to reopen in.
        let bare = SavePick::at("lonely.md".to_string());
        assert_eq!(bare.folder, None);
        assert_eq!(bare.name.as_deref(), Some("lonely.md"));
        assert!(serde_json::to_value(&bare).unwrap()["folder"].is_null());
    }

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), "x").unwrap();
    }

    #[test]
    fn a_free_name_is_kept_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_name(dir.path(), "chat.md").unwrap(), "chat.md");
    }

    #[test]
    fn a_taken_name_gets_the_next_number_and_keeps_its_extension() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "teste manual.md");
        assert_eq!(
            free_name(dir.path(), "teste manual.md").unwrap(),
            "teste manual (2).md"
        );
        touch(dir.path(), "teste manual (2).md");
        assert_eq!(
            free_name(dir.path(), "teste manual.md").unwrap(),
            "teste manual (3).md"
        );
        // Starting from a numbered name doesn't stack numbers.
        assert_eq!(
            free_name(dir.path(), "teste manual (2).md").unwrap(),
            "teste manual (3).md"
        );
        // The first gap is used, not the highest number.
        touch(dir.path(), "teste manual (3).md");
        touch(dir.path(), "teste manual (5).md");
        assert_eq!(
            free_name(dir.path(), "teste manual.md").unwrap(),
            "teste manual (4).md"
        );
    }

    #[test]
    fn free_names_handle_odd_names() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["noext", ".hidden", "a.tar.gz", "(2).md", "ç ã.jsonl"] {
            touch(dir.path(), name);
        }
        let free = |name| free_name(dir.path(), name).unwrap();
        assert_eq!(free("noext"), "noext (2)");
        assert_eq!(free(".hidden"), ".hidden (2)");
        assert_eq!(free("a.tar.gz"), "a.tar (2).gz");
        assert_eq!(free("(2).md"), "(2) (2).md");
        assert_eq!(free("ç ã.jsonl"), "ç ã (2).jsonl");
    }

    #[test]
    fn a_folder_or_a_dangling_link_counts_as_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("chat.md")).unwrap();
        assert_eq!(free_name(dir.path(), "chat.md").unwrap(), "chat (2).md");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("link.md"))
                .unwrap();
            assert_eq!(free_name(dir.path(), "link.md").unwrap(), "link (2).md");
        }
    }

    #[test]
    fn free_save_name_is_free_name_for_a_folder_string() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.md");
        assert_eq!(
            free_save_name(&dir.path().to_string_lossy(), "a.md").unwrap(),
            "a (2).md"
        );
        assert!(free_save_name("relative", "a.md").is_err());
    }

    #[test]
    fn free_name_refuses_arguments_that_are_not_a_folder_and_one_plain_file_name() {
        let outer = tempfile::tempdir().unwrap();
        let dir = outer.path().join("inner");
        std::fs::create_dir(&dir).unwrap();
        // Things a traversal or an absolute name would find.
        touch(outer.path(), "outer.md");
        touch(&dir, "inner.md");
        let outer_file = outer.path().join("outer.md");
        let absolute = outer_file.to_string_lossy().into_owned();
        for name in [
            "",
            ".",
            "..",
            "../outer.md",
            "./inner.md",
            "sub/inner.md",
            "inner.md/",
            "/inner.md",
            absolute.as_str(),
            "in\0ner.md",
        ] {
            assert!(free_name(&dir, name).is_err(), "{name:?} should be refused");
            assert!(free_save_name(&dir.to_string_lossy(), name).is_err());
        }
        // The folder must be absolute, exist and be a folder.
        assert!(free_name(Path::new("inner"), "x.md").is_err());
        assert!(free_name(Path::new(""), "x.md").is_err());
        assert!(free_name(&outer.path().join("missing"), "x.md").is_err());
        assert!(free_name(&outer_file, "x.md").is_err());
        // And a plain name in a good folder still works.
        assert_eq!(free_name(&dir, "inner.md").unwrap(), "inner (2).md");
    }

    #[test]
    fn a_name_at_the_length_limit_still_gets_a_free_name_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        // 252 ASCII characters + ".md" = 255 bytes: it exists, and every
        // numbered candidate would be too long unless the stem is cut.
        let long = format!("{}.md", "a".repeat(252));
        touch(dir.path(), &long);
        let free = free_name(dir.path(), &long).unwrap();
        assert!(free.len() <= MAX_NAME_BYTES, "{} bytes", free.len());
        assert!(free.ends_with(" (2).md"));
        assert!(free.starts_with("aaaa"));
        assert!(!dir.path().join(&free).exists());
        // The cut keeps the number moving when (2) is taken too.
        touch(dir.path(), &free);
        let next = free_name(dir.path(), &long).unwrap();
        assert!(next.len() <= MAX_NAME_BYTES);
        assert!(next.ends_with(" (3).md"));
        // Starting from the cut name doesn't stack numbers either.
        assert_eq!(free_name(dir.path(), &free).unwrap(), next);
    }

    #[test]
    fn a_cut_never_splits_a_character() {
        let dir = tempfile::tempdir().unwrap();
        // 1 + 125 × 2 + 3 = 254 bytes; room for the stem is 248, which falls
        // inside a two-byte character.
        let long = format!("x{}.md", "é".repeat(125));
        assert_eq!(long.len(), 254);
        touch(dir.path(), &long);
        let free = free_name(dir.path(), &long).unwrap();
        assert!(free.len() <= MAX_NAME_BYTES);
        assert!(free.ends_with(" (2).md"));
        assert!(!dir.path().join(&free).exists());
    }

    #[test]
    fn no_room_for_a_number_is_a_failure_not_the_taken_name() {
        let dir = tempfile::tempdir().unwrap();
        // The extension alone leaves no room for " (2)" and a stem.
        let long = format!("a.{}", "b".repeat(250));
        assert_eq!(long.len(), 252);
        touch(dir.path(), &long);
        assert!(free_name(dir.path(), &long).is_err());
    }

    #[test]
    fn a_probe_that_fails_is_an_error_not_a_free_or_taken_answer() {
        let dir = tempfile::tempdir().unwrap();
        // A name longer than the file system takes: `ENAMETOOLONG`, not "not found".
        let too_long = format!("{}.md", "a".repeat(300));
        assert!(free_name(dir.path(), &too_long).is_err());
    }

    #[test]
    fn running_out_of_numbers_is_a_failure_not_the_taken_name() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.md", "a (2).md", "a (3).md"] {
            touch(dir.path(), name);
        }
        assert!(free_name_up_to(dir.path(), "a.md", 3).is_err());
        assert_eq!(free_name_up_to(dir.path(), "a.md", 4).unwrap(), "a (4).md");
    }

    #[test]
    fn the_dialog_starts_in_the_given_folder_else_home_never_the_working_directory() {
        let given = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let given_str = given.path().to_string_lossy().into_owned();
        let home_path = home.path().to_path_buf();
        assert_eq!(
            start_folder(Some(&given_str), Some(home_path.clone())).unwrap(),
            given.path().to_path_buf()
        );
        // No folder, a missing one, a relative one or a file: home.
        let file = given.path().join("f.md");
        std::fs::write(&file, "x").unwrap();
        for bad in [
            None,
            Some("/no/such/folder/anywhere"),
            Some("relative/folder"),
            Some(file.to_str().unwrap()),
            Some(""),
        ] {
            assert_eq!(
                start_folder(bad, Some(home_path.clone())).unwrap(),
                home_path
            );
        }
    }

    #[test]
    fn an_unavailable_home_is_an_error_so_the_dialog_never_opens_without_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let removed = dir.path().join("removed-home");
        // No home at all, a removed one, a relative one, a file.
        assert!(start_folder(None, None).is_err());
        assert!(start_folder(None, Some(removed.clone())).is_err());
        assert!(start_folder(None, Some("relative/home".into())).is_err());
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(start_folder(None, Some(file)).is_err());
        // A last-export folder that is gone doesn't help either.
        assert!(start_folder(Some("/no/such/folder/anywhere"), Some(removed)).is_err());
        // But a good given folder doesn't need a home.
        let given = dir.path().to_string_lossy().into_owned();
        assert_eq!(
            start_folder(Some(&given), None).unwrap(),
            dir.path().to_path_buf()
        );
    }
}
