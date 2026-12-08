mod lookup;

use std::path::PathBuf;
use std::sync::OnceLock;

use lookup::{find_example, profile_dir};

pub fn fake_bin(example: &str) -> PathBuf {
    static CLAUDE: OnceLock<PathBuf> = OnceLock::new();
    static CODEX: OnceLock<PathBuf> = OnceLock::new();
    let slot = match example {
        "claude-fake" => &CLAUDE,
        "codex-fake" => &CODEX,
        _ => panic!("unknown fake example: {example}"),
    };
    slot.get_or_init(|| {
        let exe = std::env::current_exe().expect("current_exe");
        let profile = profile_dir(&exe).unwrap_or_else(|| {
            panic!(
                "cannot locate Cargo profile directory near {}",
                exe.display()
            )
        });
        // Always build once: an existing example may predate changes to its source.
        let mut build = std::process::Command::new(env!("CARGO"));
        build.current_dir(env!("CARGO_MANIFEST_DIR")).args([
            "build",
            "--offline",
            "-p",
            "atrium-agents",
            "--example",
            example,
        ]);
        if profile.file_name().is_some_and(|name| name == "release") {
            build.arg("--release");
        }
        if std::env::var_os("CARGO_TARGET_DIR").is_none() {
            build.env(
                "CARGO_TARGET_DIR",
                profile.parent().expect("target directory"),
            );
        }
        let status = build
            .status()
            .unwrap_or_else(|error| panic!("failed to build {example} with Cargo: {error}"));
        assert!(
            status.success(),
            "Cargo build failed for {example}: {status}"
        );
        find_example(&exe, example).unwrap_or_else(|| {
            panic!(
                "missing {example} in {} after successful Cargo build",
                profile.join("examples").display()
            )
        })
    })
    .clone()
}
