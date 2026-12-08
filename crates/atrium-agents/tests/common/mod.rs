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
        _ => panic!("unknown fake example: {example}; allowed examples: claude-fake, codex-fake"),
    };
    slot.get_or_init(|| {
        let exe = std::env::current_exe().expect("current_exe");
        let profile = profile_dir(&exe).unwrap_or_else(|| {
            panic!(
                "cannot locate Cargo profile directory near {}",
                exe.display()
            )
        });
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(format!("{example}.rs"));
        if let Some(binary) = find_example(&exe, example) {
            let modified = |path: &std::path::Path| {
                std::fs::metadata(path)
                    .and_then(|metadata| metadata.modified())
                    .unwrap_or_else(|error| {
                        panic!(
                            "cannot read modification time for {}: {error}",
                            path.display()
                        )
                    })
            };
            // Fakes don't import atrium_* crates, so only their own source makes
            // them stale. Change this rule if a fake starts depending on the lib.
            if modified(&binary) >= modified(&source) {
                return binary;
            }
        }
        // Build only missing or stale examples: nested package builds can replace
        // workspace artifacts while other test binaries or doctests still use them.
        let mut build = std::process::Command::new(env!("CARGO"));
        build.current_dir(env!("CARGO_MANIFEST_DIR")).args([
            "build",
            "--offline",
            "-p",
            "atrium-agents",
            "--example",
            example,
        ]);
        let (args, target_root) = lookup::nested_build_args(profile);
        build.args(args).env("CARGO_TARGET_DIR", target_root);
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
