use std::path::{Path, PathBuf};

pub fn nested_build_args(profile: &Path) -> (Vec<std::ffi::OsString>, PathBuf) {
    let name = profile.file_name().expect("Cargo profile name");
    let parent = profile.parent().expect("Cargo profile parent");
    let mut args = vec![
        "--profile".into(),
        if name == "debug" {
            "dev".into()
        } else {
            name.to_owned()
        },
    ];
    // Cargo writes its rustc cache at the target root, including with --target.
    let root = if parent.join(".rustc_info.json").is_file() {
        parent
    } else if let Some(root) = parent
        .parent()
        .filter(|root| root.join(".rustc_info.json").is_file())
    {
        args.extend([
            "--target".into(),
            parent.file_name().expect("Cargo target triple").to_owned(),
        ]);
        root
    } else {
        panic!(
            "unsupported Cargo target layout at {}: cannot identify target root via .rustc_info.json (including --target layouts)",
            profile.display()
        );
    };
    (args, root.to_owned())
}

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
