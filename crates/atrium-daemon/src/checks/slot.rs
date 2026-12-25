//! S8: the runner makes a run's build slot and checks it once, before the
//! first fingerprint. This asks again right before each process starts.
use std::io::{self, Read};
use std::path::Path;

use atrium_protocol::workspace::WorkspaceId;

use super::files;

/// Whether the slot's folder is still this daemon's, with the marker that
/// `atrium-checks` wrote: `<slots>/<hash>/<slot>/.atrium-slot`.
pub(super) fn verify(
    data_dir: &Path,
    slots: &Path,
    workspace: &WorkspaceId,
    slot: u32,
) -> io::Result<()> {
    let data = data_dir.as_os_str().as_encoded_bytes();
    let hash = atrium_checks::sha256_hex(&[data, workspace.0.as_bytes()].concat());
    // The cache parent is already resolved. Follow no new link on the
    // way to the root, including one at the root itself.
    let mut root = files::folder(Path::new("/"))?;
    for name in slots.strip_prefix("/").map_err(io::Error::other)? {
        root = files::folder_in(&root, name)?;
    }
    files::private(&root)?;
    let base = files::folder_in(&root, &hash[..12])?;
    files::private(&base)?;
    let folder = files::folder_in(&base, slot.to_string())?;
    files::private(&folder)?;
    let (marker, _) = files::file_in(&folder, ".atrium-slot")?;
    let expected = format!("{}\n{}\n", data_dir.display(), workspace.0);
    let mut text = Vec::new();
    marker
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut text)?;
    if text == expected.as_bytes() {
        Ok(())
    } else {
        Err(io::Error::other("another slot's marker"))
    }
}
