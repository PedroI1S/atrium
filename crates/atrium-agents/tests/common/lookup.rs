use std::path::{Path, PathBuf};

// Both Cargo layouts place the executable within five parents of the profile.
// Identify that boundary before looking for examples, so unrelated ancestor
// examples can never be selected (even when the requested example is missing).
pub fn profile_dir(exe: &Path) -> Option<&Path> {
    exe.ancestors()
        .skip(1)
        .take(5)
        .find(|dir| dir.join("deps").is_dir() || dir.join("build").is_dir())
}

pub fn find_example(exe: &Path, example: &str) -> Option<PathBuf> {
    let path = profile_dir(exe)?
        .join("examples")
        .join(format!("{example}{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}
