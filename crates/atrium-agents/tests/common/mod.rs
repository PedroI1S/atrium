use std::path::{Path, PathBuf};

// Cargo's integration-test location varies between toolchains. Search near the
// executable instead of assuming a fixed number of parents or a target directory.
fn find_example(exe: &Path, example: &str) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .take(8)
        .map(|dir| {
            dir.join("examples")
                .join(format!("{example}{}", std::env::consts::EXE_SUFFIX))
        })
        .find(|path| path.is_file())
}

pub fn fake_bin(example: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    find_example(&exe, example).unwrap_or_else(|| {
        panic!(
            "missing {example} near {}; build the atrium-agents examples with the same toolchain, target and profile before running these tests",
            exe.display()
        )
    })
}

#[test]
fn finds_examples_across_cargo_layouts() {
    let root = std::env::temp_dir().join(format!(
        "atrium-fake-lookup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = root.join("custom-target/debug");
    let examples = profile.join("examples");
    std::fs::create_dir_all(&examples).unwrap();
    let fake = examples.join(format!("test-fake{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&fake, b"").unwrap();
    for relative in ["deps/test", "build/package/hash/out/test"] {
        assert_eq!(
            find_example(&profile.join(relative), "test-fake"),
            Some(fake.clone())
        );
    }
    assert_eq!(find_example(&profile.join("deps/test"), "missing"), None);
    assert_eq!(
        find_example(&profile.join("a/b/c/d/e/f/g/h/test"), "test-fake"),
        None
    );
    std::fs::remove_dir_all(root).unwrap();
}
