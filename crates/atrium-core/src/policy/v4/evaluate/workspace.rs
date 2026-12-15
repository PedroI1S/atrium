//! S1 (`docs/contracts/m2-stage1.md` §4): what a setting says about the
//! Clear parts of a call that no rule covers, for a workspace thread.
//!
//! Everything else of rev 4 §1 stays in `decide`: this is only its last
//! step's "the preset", for a call whose [`PolicyInput::folder`] is set.

use std::path::Path;

use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::Preset;

use super::record_exhausted;
use crate::PolicyInput;
use crate::policy::model::{
    AccessMode, ComputeBudget, Exhausted, FsCaps, PartId, PartResult, ProtectedSet, Target,
    TargetOrigin, TargetResolution,
};
use crate::policy::v4::paths::sensitive::{fold_extended_component_tracked, under_bytes};
use crate::policy::v4::paths::{PathResolver, resolve_literal};

/// The Clear parts of a call that no rule covers, taken together: the call
/// is Allow only if the setting authorizes all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClearParts {
    /// Not a workspace call: rev 4's presets, with Home's read-only list.
    Home { read_only: bool },
    /// A workspace call: S1's table.
    Workspace(ClearKind),
}

/// The rows of S1's table for Clear parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClearKind {
    /// File reads and searches, and commands on Home's read-only list.
    ReadOnly,
    /// File-tool writes, every path contained, none git metadata.
    ContainedWrite,
    /// Any other Clear part.
    Other,
}

impl ClearParts {
    /// Whether `preset` alone authorizes these parts.
    pub(super) fn authorized_by(self, preset: Preset) -> bool {
        match self {
            Self::Home { read_only } => match preset {
                Preset::Careful => false,
                Preset::Home | Preset::Normal | Preset::Trusted => read_only,
                Preset::FullAccess => true,
            },
            Self::Workspace(kind) => match preset {
                // a workspace thread can't have Home; if one did, it gets
                // the strictest row
                Preset::Careful | Preset::Home => kind == ClearKind::ReadOnly,
                Preset::Normal => kind != ClearKind::Other,
                Preset::Trusted | Preset::FullAccess => true,
            },
        }
    }
}

/// The parts of a call that isn't a file tool's: a command line (`read_only`:
/// every uncovered unit is on Home's read-only list), a fetch or an MCP call.
pub(super) fn clear_parts(input: &PolicyInput<'_>, read_only: bool) -> ClearParts {
    match input.folder {
        None => ClearParts::Home { read_only },
        Some(_) if read_only => ClearParts::Workspace(ClearKind::ReadOnly),
        Some(_) => ClearParts::Workspace(ClearKind::Other),
    }
}

/// The parts of a file tool's call.
#[allow(clippy::too_many_arguments)]
pub(super) fn clear_path_parts(
    input: &PolicyInput<'_>,
    paths: &[String],
    targets: &[Target],
    read_only: bool,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
    parts: &mut Vec<PartResult>,
) -> ClearParts {
    let parts_so_far = clear_parts(input, read_only);
    let Some(folder) = input.folder else {
        return parts_so_far;
    };
    let write = matches!(
        input.check.kind,
        ToolKind::Edit | ToolKind::Delete | ToolKind::Move
    );
    // Only Normal tells a contained write from any other Clear part, so no
    // other setting spends the call's budget on it.
    if !write || input.preset != Preset::Normal {
        return parts_so_far;
    }
    match writes_contained(
        input, folder, paths, targets, protected, resolver, fs_caps, budget,
    ) {
        Ok(true) => ClearParts::Workspace(ClearKind::ContainedWrite),
        Ok(false) => parts_so_far,
        Err(e) => {
            record_exhausted(parts, PartId::WholeCall, e.reason);
            parts_so_far
        }
    }
}

/// S1's "every path contained, none git metadata". Each path counts twice:
/// where it resolves to, and the entry it names (a delete or a move acts on
/// a link itself).
#[allow(clippy::too_many_arguments)]
fn writes_contained(
    input: &PolicyInput<'_>,
    folder: &Path,
    paths: &[String],
    targets: &[Target],
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    // a move that names one path says nothing about the other
    let fewest = if input.check.kind == ToolKind::Move {
        2
    } else {
        1
    };
    if paths.len() < fewest || targets.len() != paths.len() {
        return Ok(false);
    }
    let bounds = Bounds::new(input, folder, protected, budget)?;
    let Some(bounds) = bounds else {
        return Ok(false);
    };
    for (index, (path, target)) in paths.iter().zip(targets).enumerate() {
        if target.origin != (TargetOrigin::SubjectPath { path_index: index }) {
            return Ok(false);
        }
        let TargetResolution::Resolved { canonical, .. } = &target.resolution else {
            return Ok(false);
        };
        if !bounds.holds(canonical, budget)? {
            return Ok(false);
        }
        let Some(entry) =
            named_entry(path.as_bytes(), index, protected, resolver, fs_caps, budget)?
        else {
            return Ok(false);
        };
        if !bounds.holds(&entry, budget)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The folder a thread may write in, and the git folders it may not.
struct Bounds {
    folder: Vec<u8>,
    /// As given, for the ancestor check.
    git_dirs: Vec<Vec<u8>>,
    /// Folded, for the metadata check.
    git_dirs_folded: Vec<Vec<u8>>,
}

impl Bounds {
    /// `None` for a folder that contains nothing safely: a relative one, or
    /// the home folder or one that holds it (the daemon refuses such roots).
    fn new(
        input: &PolicyInput<'_>,
        folder: &Path,
        protected: &ProtectedSet,
        budget: &mut ComputeBudget,
    ) -> Result<Option<Self>, Exhausted> {
        let folder = path_bytes(folder, budget)?;
        if !folder.starts_with(b"/") || under_bytes(&protected.home, &folder).is_some() {
            return Ok(None);
        }
        let mut git_dirs = Vec::new();
        let mut git_dirs_folded = Vec::new();
        budget.charge_alloc(
            input
                .git_dirs
                .len()
                .saturating_mul(2 * std::mem::size_of::<Vec<u8>>()),
        )?;
        for dir in input.git_dirs {
            let dir = path_bytes(dir, budget)?;
            git_dirs_folded.push(fold_extended_component_tracked(&dir, budget)?.0);
            git_dirs.push(dir);
        }
        Ok(Some(Self {
            folder,
            git_dirs,
            git_dirs_folded,
        }))
    }

    /// Whether `path` is strictly inside the folder, isn't git metadata and
    /// doesn't hold any. The folder is compared byte for byte and git's
    /// names folded, so a spelling either reading doubts isn't contained.
    fn holds(&self, path: &[u8], budget: &mut ComputeBudget) -> Result<bool, Exhausted> {
        budget
            .charge((path.len() as u64).saturating_mul(2 * self.git_dirs.len() as u64 + 1) + 1)?;
        match under_bytes(path, &self.folder) {
            None | Some(b"") => return Ok(false),
            Some(_) => {}
        }
        if self
            .git_dirs
            .iter()
            .any(|dir| under_bytes(dir, path).is_some())
        {
            return Ok(false);
        }
        let folded = fold_extended_component_tracked(path, budget)?.0;
        Ok(!folded.split(|&b| b == b'/').any(|name| name == b".git")
            && !self
                .git_dirs_folded
                .iter()
                .any(|dir| under_bytes(&folded, dir).is_some()))
    }
}

fn path_bytes(path: &Path, budget: &mut ComputeBudget) -> Result<Vec<u8>, Exhausted> {
    budget.charge_alloc(path.as_os_str().len())?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(path.as_os_str().as_bytes().to_vec())
    }
    #[cfg(not(unix))]
    Ok(path.to_string_lossy().into_owned().into_bytes())
}

/// The directory entry `raw` names: its folder resolved, plus its last name,
/// which isn't followed if it is a link. `None` when there is no such name
/// (`..`, `.`, `~`) or the folder doesn't resolve.
fn named_entry(
    raw: &[u8],
    path_index: usize,
    protected: &ProtectedSet,
    resolver: &dyn PathResolver,
    fs_caps: &mut FsCaps,
    budget: &mut ComputeBudget,
) -> Result<Option<Vec<u8>>, Exhausted> {
    budget.charge(raw.len() as u64 + 1)?;
    let end = raw
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(0, |last| last + 1);
    let raw = &raw[..end];
    let (folder, name): (&[u8], &[u8]) = match raw.iter().rposition(|&b| b == b'/') {
        Some(0) => (b"/", &raw[1..]),
        Some(slash) => (&raw[..slash], &raw[slash + 1..]),
        None => (&protected.cwd, raw),
    };
    if matches!(name, b"" | b"." | b"..") || raw == b"~" {
        return Ok(None);
    }
    let resolved = resolve_literal(
        folder,
        &protected.cwd,
        &protected.home,
        TargetOrigin::SubjectPath { path_index },
        AccessMode::Write,
        resolver,
        fs_caps,
        budget,
    )?;
    let TargetResolution::Resolved { canonical, .. } = resolved.resolution else {
        return Ok(None);
    };
    budget.charge_alloc(canonical.len() + name.len() + 1)?;
    let mut entry = canonical;
    if entry.last() != Some(&b'/') {
        entry.push(b'/');
    }
    entry.extend_from_slice(name);
    Ok(Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESETS: [Preset; 5] = [
        Preset::Home,
        Preset::Careful,
        Preset::Normal,
        Preset::Trusted,
        Preset::FullAccess,
    ];

    #[test]
    fn s1_rows_are_the_contracts() {
        let allowed = |parts: ClearParts| PRESETS.map(|p| parts.authorized_by(p));
        assert_eq!(
            allowed(ClearParts::Workspace(ClearKind::ReadOnly)),
            [true; 5]
        );
        assert_eq!(
            allowed(ClearParts::Workspace(ClearKind::ContainedWrite)),
            [false, false, true, true, true]
        );
        assert_eq!(
            allowed(ClearParts::Workspace(ClearKind::Other)),
            [false, false, false, true, true]
        );
        // rev 4's own, for a call without a folder
        assert_eq!(
            allowed(ClearParts::Home { read_only: true }),
            [true, false, true, true, true]
        );
        assert_eq!(
            allowed(ClearParts::Home { read_only: false }),
            [false, false, false, false, true]
        );
    }
}
