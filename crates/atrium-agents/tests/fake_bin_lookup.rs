#[path = "common/lookup.rs"]
mod lookup;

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
    std::fs::create_dir_all(root.join("custom-target")).unwrap();
    std::fs::write(root.join("custom-target/.rustc_info.json"), b"{}").unwrap();
    for (layout, expected_profile, target) in [
        ("debug", "dev", None),
        ("release", "release", None),
        ("foo", "foo", None),
        (
            "x86_64-unknown-linux-gnu/foo",
            "foo",
            Some("x86_64-unknown-linux-gnu"),
        ),
    ] {
        let profile = root.join("custom-target").join(layout);
        let (args, target_root) = lookup::nested_build_args(&profile);
        let mut expected: Vec<std::ffi::OsString> =
            vec!["--profile".into(), expected_profile.into()];
        if let Some(target) = target {
            expected.extend(["--target".into(), target.into()]);
        }
        assert_eq!(args, expected);
        assert_eq!(target_root, root.join("custom-target"));
        let examples = profile.join("examples");
        std::fs::create_dir_all(&examples).unwrap();
        std::fs::create_dir_all(profile.join("deps")).unwrap();
        std::fs::create_dir_all(profile.join("build/package/hash/out")).unwrap();
        let fake = examples.join(format!("test-fake{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&fake, b"").unwrap();
        for relative in ["deps/test", "build/package/hash/out/test"] {
            let exe = profile.join(relative);
            assert_eq!(lookup::find_example(&exe, "test-fake"), Some(fake.clone()));
            assert_eq!(lookup::profile_dir(&exe), Some(profile.as_path()));
            // A missing profile example must not fall through to an ancestor.
            let unrelated = root.join("examples");
            std::fs::create_dir_all(&unrelated).unwrap();
            std::fs::write(
                unrelated.join(format!("missing{}", std::env::consts::EXE_SUFFIX)),
                b"",
            )
            .unwrap();
            assert_eq!(lookup::find_example(&exe, "missing"), None);
        }
        assert_eq!(
            lookup::find_example(&profile.join("a/b/c/d/e/f/g/h/test"), "test-fake"),
            None
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
