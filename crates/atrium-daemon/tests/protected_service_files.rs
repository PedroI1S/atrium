//! M1-53 (gate review N4 = O1.1, M1): Atrium's login service files and its
//! app can't be written by a session (`atrium-self`; D-050, contract §9),
//! under FullAccess and Home, whether the files exist yet or not. Checked
//! through the session gate of a real daemon in a temporary home; nothing
//! here touches the user's `~/Library` or `~/.config`.

mod common;

use std::path::{Path, PathBuf};

use atrium_agents::{GateDecision, ToolCheck};
use atrium_protocol::agent::{Provider, ToolKind};
use atrium_protocol::policy::{Preset, ToolSubject};
use atrium_protocol::wire::AgentLaunch;
use common::{Rig, Script};
use serde_json::json;

const SELF_DENY: &str = "Always blocked (atrium-self)";

fn launch(preset: Preset) -> AgentLaunch {
    AgentLaunch::Native {
        provider: Provider::Claude,
        model: None,
        effort: None,
        preset,
    }
}

/// A session of the scripted adapter under `preset`, ready to ask its gate.
async fn session(rig: &mut Rig, preset: Preset) -> Script {
    let mut wire = rig.dev().await;
    wire.start_thread(launch(preset), Some("go")).await;
    rig.script().await
}

fn file_tool(name: &str, path: &str) -> ToolCheck {
    ToolCheck {
        call_id: None,
        name: name.into(),
        kind: ToolKind::Edit,
        title: Some(format!("{name} {path}")),
        input: json!({ "file_path": path, "content": "x" }),
        subject: ToolSubject::Paths {
            paths: vec![path.into()],
            glob: None,
            recursive: false,
        },
        turn: 1,
    }
}

fn shell(line: &str) -> ToolCheck {
    ToolCheck {
        call_id: None,
        name: "Bash".into(),
        kind: ToolKind::Execute,
        title: Some(line.into()),
        input: json!({ "command": line }),
        subject: ToolSubject::Command {
            line: line.into(),
            cwd: None,
        },
        turn: 1,
    }
}

/// Every way the brief names of writing `target` (`spelled` is how a shell
/// line names it).
fn writes(target: &str, spelled: &str) -> Vec<ToolCheck> {
    vec![
        file_tool("Write", target),
        file_tool("Edit", target),
        shell(&format!("cp x {spelled}")),
        shell(&format!("mv x {spelled}")),
        shell(&format!("ln -sf x {spelled}")),
        shell(&format!("tee {spelled}")),
        shell(&format!("rm {spelled}")),
    ]
}

async fn assert_self_denied(script: &Script, checks: &[ToolCheck], what: &str) {
    for check in checks {
        match script.config.gate.check(check).await {
            GateDecision::Deny { reason } if reason.starts_with(SELF_DENY) => {}
            other => panic!(
                "{what}: {} {:?} should be HardDeny atrium-self, got {other:?}",
                check.name, check.subject
            ),
        }
    }
}

fn text(path: &Path) -> String {
    path.to_str().expect("a UTF-8 temp path").to_owned()
}

/// The service files `atrium_host::lifecycle` installs on this platform, as
/// (absolute path under the test's home, `~` spelling).
fn service_files(home: &Path) -> Vec<(PathBuf, String)> {
    #[cfg(target_os = "macos")]
    let rel: &[&str] = &["Library/LaunchAgents/dev.atrium.daemon.plist"];
    #[cfg(target_os = "linux")]
    let rel: &[&str] = &[
        ".config/systemd/user/atriumd.service",
        ".config/systemd/user/default.target.wants/atriumd.service",
    ];
    rel.iter()
        .map(|rel| (home.join(rel), format!("~/{rel}")))
        .collect()
}

/// Creates the service files as an install would: the plist as a file, the
/// unit as a file and its wants entry as a link to it.
fn install_fake_service_files(home: &Path) {
    let files = service_files(home);
    let (service, _) = &files[0];
    std::fs::create_dir_all(service.parent().expect("a folder")).expect("folder");
    std::fs::write(service, "fake").expect("service file");
    for (link, _) in &files[1..] {
        std::fs::create_dir_all(link.parent().expect("a folder")).expect("folder");
        std::os::unix::fs::symlink(service, link).expect("link");
    }
}

async fn service_files_are_self_denied(preset: Preset) {
    let mut rig = Rig::start().await;
    let home = rig.home.clone();
    let script = session(&mut rig, preset).await;
    // Before they exist: no `Library/LaunchAgents` or `.config` folder yet.
    for (path, tilde) in service_files(&home) {
        let absolute = text(&path);
        assert_self_denied(&script, &writes(&absolute, &absolute), "missing").await;
        assert_self_denied(&script, &writes(&absolute, &tilde), "missing, ~").await;
    }
    // Once installed.
    install_fake_service_files(&home);
    for (path, tilde) in service_files(&home) {
        let absolute = text(&path);
        assert_self_denied(&script, &writes(&absolute, &absolute), "installed").await;
        assert_self_denied(&script, &writes(&absolute, &tilde), "installed, ~").await;
    }
    rig.stop(true).await;
}

#[tokio::test]
async fn service_files_are_hard_denied_under_full_access() {
    service_files_are_self_denied(Preset::FullAccess).await;
}

#[tokio::test]
async fn service_files_are_hard_denied_under_home() {
    service_files_are_self_denied(Preset::Home).await;
}

/// Another program's file beside Atrium's is no business of `atrium-self`:
/// FullAccess allows the write, Home asks, as before the fix.
#[tokio::test]
async fn an_unrelated_file_beside_the_service_files_is_unchanged() {
    for (preset, want_allow) in [(Preset::FullAccess, true), (Preset::Home, false)] {
        let mut rig = Rig::start().await;
        let home = rig.home.clone();
        let script = session(&mut rig, preset).await;
        install_fake_service_files(&home);
        for rel in [
            "Library/LaunchAgents/com.example.other.plist",
            ".config/systemd/user/other.service",
        ] {
            let path = text(&home.join(rel));
            for check in [file_tool("Write", &path), shell(&format!("touch ~/{rel}"))] {
                let decision = script.config.gate.check(&check).await;
                if want_allow {
                    assert_eq!(decision, GateDecision::Allow, "{preset:?} {check:?}");
                } else {
                    assert!(
                        matches!(decision, GateDecision::Ask { .. }),
                        "{preset:?} {check:?}: {decision:?}"
                    );
                }
            }
        }
        rig.stop(true).await;
    }
}

/// The app beside the daemon (here, beside the test binary that runs the
/// daemon) is protected too.
#[tokio::test]
async fn the_app_beside_the_daemon_is_hard_denied() {
    let exe = std::fs::canonicalize(std::env::current_exe().expect("exe")).expect("canonical");
    let app = text(&exe.parent().expect("a folder").join("atrium"));
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::start().await;
        let script = session(&mut rig, preset).await;
        assert_self_denied(&script, &writes(&app, &app), "app").await;
        rig.stop(true).await;
    }
}
