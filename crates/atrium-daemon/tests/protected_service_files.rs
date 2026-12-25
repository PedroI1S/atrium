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

/// The unit's drop-in folder and a drop-in in it, relative to the home.
#[cfg(target_os = "linux")]
const DROP_IN_DIR: &str = ".config/systemd/user/atriumd.service.d";
#[cfg(target_os = "linux")]
const DROP_IN_CONF: &str = ".config/systemd/user/atriumd.service.d/override.conf";

/// Every write of `override.conf` in the drop-in folder (absolute and `~`),
/// and removing the folder, is HardDeny `atrium-self`.
#[cfg(target_os = "linux")]
async fn assert_drop_in_self_denied(script: &Script, home: &Path, stage: &str) {
    let conf = text(&home.join(DROP_IN_CONF));
    let tilde = format!("~/{DROP_IN_CONF}");
    assert_self_denied(script, &writes(&conf, &conf), stage).await;
    assert_self_denied(script, &writes(&conf, &tilde), stage).await;
    let folder = text(&home.join(DROP_IN_DIR));
    assert_self_denied(script, &[shell(&format!("rm -rf {folder}"))], stage).await;
}

/// Linux: a drop-in in the unit's own `atriumd.service.d` folder is applied
/// over the unit at login (an `ExecStart=` there replaces the daemon), so
/// the folder is protected as a tree, whether it exists yet or not (review
/// round 1, finding 1).
#[cfg(target_os = "linux")]
async fn the_drop_in_folder_is_self_denied(preset: Preset) {
    let mut rig = Rig::start().await;
    let home = rig.home.clone();
    let script = session(&mut rig, preset).await;
    // Nothing installed: no `.config` folder yet.
    assert_drop_in_self_denied(&script, &home, "missing").await;
    // The unit installed, the drop-in folder still missing.
    install_fake_service_files(&home);
    assert_drop_in_self_denied(&script, &home, "unit installed").await;
    // A drop-in already there.
    std::fs::create_dir_all(home.join(DROP_IN_DIR)).expect("drop-in folder");
    std::fs::write(home.join(DROP_IN_CONF), "[Service]\nNice=5\n").expect("drop-in");
    assert_drop_in_self_denied(&script, &home, "drop-in present").await;
    rig.stop(true).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_unit_drop_in_folder_is_hard_denied_under_full_access() {
    the_drop_in_folder_is_self_denied(Preset::FullAccess).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_unit_drop_in_folder_is_hard_denied_under_home() {
    the_drop_in_folder_is_self_denied(Preset::Home).await;
}

/// Review round 1, finding 3: the test rig never takes the runner's
/// `XDG_CONFIG_HOME`; the service files are placed by the test's home.
#[test]
fn the_rig_leaves_xdg_config_home_unset() {
    let rig = Rig::in_folder(common::folder());
    assert_eq!(rig.options().xdg_config_home, None);
}

/// Linux: an `XDG_CONFIG_HOME` given through the options places the
/// protected unit, its link and its drop-in folder there, and the default
/// `~/.config` place stays protected too.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_service_files_follow_the_xdg_config_home_option() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    let xdg = rig.folder.path().join("xdg");
    let given = xdg.clone().into_os_string();
    rig.boot(|options| options.xdg_config_home = Some(given.clone()))
        .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    for config in [xdg, home.join(".config")] {
        for rel in [
            "systemd/user/atriumd.service",
            "systemd/user/default.target.wants/atriumd.service",
            "systemd/user/atriumd.service.d/override.conf",
        ] {
            let path = text(&config.join(rel));
            assert_self_denied(&script, &writes(&path, &path), rel).await;
        }
    }
    rig.stop(true).await;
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
        // (On Linux, no unit of another program in `~/.config/systemd/user`
        // either: the whole folder is protected, D-234.)
        for rel in ["Library/LaunchAgents/com.example.other.plist"] {
            let path = text(&home.join(rel));
            for check in [file_tool("Write", &path), shell(&format!("touch ~/{rel}"))] {
                let decision = script.config.gate.check(&check).await;
                if want_allow {
                    assert_eq!(decision, GateDecision::Allow, "{preset:?} {check:?}");
                } else {
                    // read in full: FullAccess would run an Unread one too
                    assert!(
                        matches!(&decision, GateDecision::Ask { ticket } if ticket.unread.is_none()),
                        "{preset:?} {check:?}: {decision:?}"
                    );
                }
            }
        }
        rig.stop(true).await;
    }
}

/// A folder holding a daemon executable (`atriumd`), with `extra` more
/// empty files beside it and, if `with_app`, the app (`atrium`). Returns the
/// daemon's path.
fn daemon_folder(rig: &Rig, extra: usize, with_app: bool) -> PathBuf {
    let bin = rig.folder.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    for k in 0..extra {
        std::fs::File::create(bin.join(format!("f{k:05}"))).expect("a file");
    }
    std::fs::write(bin.join("atriumd"), "").expect("daemon");
    if with_app {
        std::fs::write(bin.join("atrium"), "").expect("app");
    }
    bin.join("atriumd")
}

/// The app beside the daemon is protected too.
#[tokio::test]
async fn the_app_beside_the_daemon_is_hard_denied() {
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let daemon = daemon_folder(&rig, 0, true);
        let app = text(&daemon.with_file_name("atrium"));
        rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
            .await;
        let script = session(&mut rig, preset).await;
        assert_self_denied(&script, &writes(&app, &app), "app").await;
        rig.stop(true).await;
    }
}

/// Asserts an ordinary write in the home (a file in a project folder) asks,
/// rememberable and fully read.
async fn assert_rememberable(script: &Script, home: &Path, what: &str) {
    for check in [
        Script::write_check(1, "proj/notes.txt"),
        file_tool("Write", &text(&home.join("proj/a.txt"))),
    ] {
        match script.config.gate.check(&check).await {
            GateDecision::Ask { ticket } => {
                assert!(ticket.rememberable, "{what}: {check:?}: {ticket:?}");
                assert_eq!(ticket.unread, None, "{what}: {check:?}");
            }
            other => panic!("{what}: {check:?} should ask, got {other:?}"),
        }
    }
}

/// Review round 1, finding 2: beside a daemon in a small folder (a dev tree
/// where the app isn't built yet), a missing `atrium` is protected, so an
/// agent can't plant one for the user to start; ordinary approvals stay
/// rememberable.
#[tokio::test]
async fn a_missing_app_beside_a_daemon_in_a_small_folder_is_hard_denied() {
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let daemon = daemon_folder(&rig, 0, false);
        let app = text(&daemon.with_file_name("atrium"));
        rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
            .await;
        let script = session(&mut rig, preset).await;
        assert_self_denied(&script, &writes(&app, &app), "missing app").await;
        if preset == Preset::Home {
            assert_rememberable(&script, &home, "missing app, small folder").await;
        }
        rig.stop(true).await;
    }
}

/// M1-53 verification regression: protecting the service files and the app
/// must not make ordinary approvals non-rememberable. The daemon here sits in
/// a folder larger than one check's listing budget (as a build's
/// `target/debug/deps` is), first with no app beside it (left out: past
/// `APP_FOLDER_MAX_ENTRIES`), then with one; the service files are first
/// missing, then installed.
#[tokio::test]
async fn an_ordinary_approval_stays_rememberable_with_the_new_protected_paths() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    // More entries than `FS_MAX_ENTRIES_READ` (16,384) in the daemon's folder.
    let daemon = daemon_folder(&rig, 17_000, false);

    rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
        .await;
    let script = session(&mut rig, Preset::Home).await;
    assert_rememberable(&script, &home, "no app, no service files").await;
    install_fake_service_files(&home);
    assert_rememberable(&script, &home, "no app, service files installed").await;
    rig.stop(true).await;

    // The app appears beside the daemon; a daemon started now protects it.
    std::fs::write(daemon.with_file_name("atrium"), "").expect("app");
    rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
        .await;
    let script = session(&mut rig, Preset::Home).await;
    assert_rememberable(&script, &home, "app beside the daemon").await;
    let app = text(&daemon.with_file_name("atrium"));
    assert_self_denied(&script, &writes(&app, &app), "app in a large folder").await;
    rig.stop(true).await;
}

/// M1-56, the cause of the Linux failure above: the gate lists the folders
/// of the protected paths against one listing budget per check, in the
/// daemon's order. A daemon folder past that budget, listed before the
/// service files, used it up, so the folder holding the service files could
/// not be listed; a service file missing there (the unit's drop-in folder
/// always is) had no identity, and every call was Unread. That is a home
/// where the service files' folder exists and they don't: every Mac
/// (`~/Library/LaunchAgents`), and a Linux home with any user unit. No link
/// is needed. An ordinary write stays a rememberable, fully read ask
/// (contract `m1.md` §5 "Remember", §9 Home; rev 4 §1, §2: Clear in Home is
/// the preset's Ask), and the missing service files there stay HardDeny
/// `atrium-self` (`m1.md` §9 "Atrium's own paths"; rev 4 §1 step 2).
#[tokio::test]
async fn a_service_files_folder_without_them_stays_rememberable_beside_a_large_daemon_folder() {
    for preset in [Preset::Home, Preset::FullAccess] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        // More entries than `FS_MAX_ENTRIES_READ` (16,384).
        let daemon = daemon_folder(&rig, 17_000, false);
        // The folders that hold the service files, with another program's
        // file in each, and no service file.
        for (path, _) in service_files(&home) {
            let folder = path.parent().expect("a folder");
            std::fs::create_dir_all(folder).expect("folder");
            std::fs::write(folder.join("other.service"), "other").expect("a file");
        }
        rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
            .await;
        let script = session(&mut rig, preset).await;
        if preset == Preset::Home {
            assert_rememberable(&script, &home, "service files' folder, no files").await;
        }
        for (path, tilde) in service_files(&home) {
            let absolute = text(&path);
            assert_self_denied(&script, &writes(&absolute, &absolute), "folder only").await;
            assert_self_denied(&script, &writes(&absolute, &tilde), "folder only, ~").await;
        }
        rig.stop(true).await;
    }
}

/// M1 gate round 2, finding 9 (Linux): systemd's user manager merges
/// `service.d/*.conf` into every user service, `atriumd.service` included, and
/// reads units and drop-ins from `$XDG_DATA_HOME/systemd/user` and
/// `$XDG_RUNTIME_DIR/systemd/user` too. Every one is HardDeny `atrium-self`
/// under FullAccess, before it exists, in the default places and in the ones
/// the environment names.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_other_systemd_user_places_are_hard_denied_under_full_access() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    let config = rig.folder.path().join("xdg-config");
    let data = rig.folder.path().join("xdg-data");
    let runtime = rig.folder.path().join("xdg-run");
    let (c, d, r) = (
        config.clone().into_os_string(),
        data.clone().into_os_string(),
        runtime.clone().into_os_string(),
    );
    rig.boot(|options| {
        options.xdg_config_home = Some(c.clone());
        options.xdg_data_home = Some(d.clone());
        options.xdg_runtime_dir = Some(r.clone());
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    let mut targets = vec![
        config.join("systemd/user/service.d/override.conf"),
        home.join(".config/systemd/user/service.d/override.conf"),
    ];
    for base in [
        data.join("systemd/user"),
        home.join(".local/share/systemd/user"),
        runtime.join("systemd/user"),
    ] {
        targets.push(base.join("atriumd.service"));
        targets.push(base.join("atriumd.service.d/override.conf"));
        targets.push(base.join("service.d/override.conf"));
    }
    for target in targets {
        let path = text(&target);
        assert_self_denied(&script, &writes(&path, &path), &path).await;
    }
    let tilde = "~/.local/share/systemd/user/atriumd.service.d/override.conf";
    let path = text(&home.join(".local/share/systemd/user/atriumd.service.d/override.conf"));
    assert_self_denied(&script, &writes(&path, tilde), "~ spelling").await;
    rig.stop(true).await;
}

/// The same, with no `XDG_*` given: the home's default places.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_default_systemd_user_places_are_hard_denied_under_full_access() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    rig.boot(|options| {
        options.xdg_config_home = None;
        options.xdg_data_home = None;
        options.xdg_runtime_dir = None;
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    for rel in [
        ".config/systemd/user/service.d/override.conf",
        ".local/share/systemd/user/atriumd.service",
        ".local/share/systemd/user/atriumd.service.d/override.conf",
        ".local/share/systemd/user/service.d/override.conf",
    ] {
        let path = text(&home.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
        assert_self_denied(&script, &writes(&path, &format!("~/{rel}")), rel).await;
    }
    rig.stop(true).await;
}

/// The new paths in a large daemon folder keep ordinary approvals
/// rememberable (they are listed before the daemon's folder).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_systemd_user_places_stay_rememberable_beside_a_large_daemon_folder() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let daemon = daemon_folder(&rig, 17_000, false);
    // The folders exist, with another program's file and none of ours.
    for rel in [".config/systemd/user", ".local/share/systemd/user"] {
        std::fs::create_dir_all(home.join(rel)).expect("folder");
        std::fs::write(home.join(rel).join("other.service"), "o").expect("file");
    }
    rig.boot(|options| options.daemon_executable = Some(daemon.clone()))
        .await;
    let script = session(&mut rig, Preset::Home).await;
    assert_rememberable(&script, &home, "systemd user folders, large daemon folder").await;
    let path = text(&home.join(".local/share/systemd/user/atriumd.service.d/x.conf"));
    assert_self_denied(&script, &writes(&path, &path), "missing drop-in").await;
    rig.stop(true).await;
}

/// M1-61 round 2, finding 1 (Linux): every user-writable place
/// `systemd.unit(5)` lists for `--user` can change how `atriumd` starts:
/// `user.control`, the runtime `transient` and generator folders, as well as
/// the unit folders. In each, the unit, its drop-ins, `service.d`, its
/// `.wants`/`.requires` folders and the `default.target.wants` link are
/// HardDeny `atrium-self` under FullAccess.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_user_unit_search_place_is_hard_denied_under_full_access() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    let config = rig.folder.path().join("xdg-config");
    let data = rig.folder.path().join("xdg-data");
    let runtime = rig.folder.path().join("xdg-run");
    let (c, d, r) = (
        config.clone().into_os_string(),
        data.clone().into_os_string(),
        runtime.clone().into_os_string(),
    );
    rig.boot(|options| {
        options.xdg_config_home = Some(c.clone());
        options.xdg_data_home = Some(d.clone());
        options.xdg_runtime_dir = Some(r.clone());
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    let mut dirs = vec![
        config.join("systemd/user.control"),
        home.join(".config/systemd/user.control"),
        data.join("systemd/user"),
        home.join(".local/share/systemd/user"),
    ];
    for sub in [
        "user",
        "user.control",
        "transient",
        "generator",
        "generator.early",
        "generator.late",
    ] {
        dirs.push(runtime.join("systemd").join(sub));
    }
    for dir in dirs {
        for rel in [
            "atriumd.service",
            "atriumd.service.d/override.conf",
            "service.d/override.conf",
            "atriumd.service.wants/evil.service",
            "atriumd.service.requires/evil.service",
            "atriumd.service.upholds/evil.service",
            "default.target.wants/atriumd.service",
        ] {
            let path = text(&dir.join(rel));
            assert_self_denied(&script, &writes(&path, &path), &path).await;
        }
    }
    // The config `user` folder's dependency folders too.
    for base in [
        config.join("systemd/user"),
        home.join(".config/systemd/user"),
    ] {
        for rel in [
            "atriumd.service.wants/evil.service",
            "atriumd.service.requires/evil.service",
            "atriumd.service.upholds/evil.service",
        ] {
            let path = text(&base.join(rel));
            assert_self_denied(&script, &writes(&path, &path), &path).await;
        }
    }
    rig.stop(true).await;
}

/// With the new folders existing and holding other programs' files, in a
/// home beside a large daemon folder, ordinary approvals stay rememberable
/// (the protected entries are listed before the daemon's folder).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_user_unit_search_places_stay_rememberable_beside_a_large_daemon_folder() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    let runtime = rig.folder.path().join("xdg-run");
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let daemon = daemon_folder(&rig, 17_000, false);
    let mut folders = vec![
        home.join(".config/systemd/user.control"),
        home.join(".local/share/systemd/user"),
    ];
    for sub in [
        "user",
        "user.control",
        "transient",
        "generator",
        "generator.early",
        "generator.late",
    ] {
        folders.push(runtime.join("systemd").join(sub));
    }
    for folder in &folders {
        std::fs::create_dir_all(folder).expect("folder");
        std::fs::write(folder.join("other.service"), "o").expect("file");
    }
    let r = runtime.clone().into_os_string();
    rig.boot(|options| {
        options.daemon_executable = Some(daemon.clone());
        options.xdg_runtime_dir = Some(r.clone());
    })
    .await;
    let script = session(&mut rig, Preset::Home).await;
    assert_rememberable(
        &script,
        &home,
        "user unit search places, large daemon folder",
    )
    .await;
    let path = text(&runtime.join("systemd/transient/atriumd.service.d/x.conf"));
    assert_self_denied(&script, &writes(&path, &path), "missing transient drop-in").await;
    rig.stop(true).await;
}

/// M1-61 round 3, finding 1 (Linux): the user manager's search path can
/// differ from the daemon's environment (its own `XDG_CONFIG_DIRS`,
/// `SYSTEMD_UNIT_PATH`). The daemon asks `systemctl --user show -p UnitPath --value`
/// (a fake answer here) and protects every path it reports, with the
/// daemon's own `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` entries.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_user_managers_own_unit_paths_are_hard_denied_under_full_access() {
    let mut rig = Rig::in_folder(common::folder());
    let root = rig.folder.path().to_owned();
    let answer = format!(
        "{0}/extra/systemd/user\nrelative/ignored\n{0}/unit-path-override\n",
        root.display()
    );
    let (cfg_dirs, data_dirs) = (
        format!("{0}/cfg-a:{0}/cfg-b", root.display()),
        format!("{0}/data-a", root.display()),
    );
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
        options.xdg_config_dirs = Some(cfg_dirs.clone().into());
        options.xdg_data_dirs = Some(data_dirs.clone().into());
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    for rel in [
        "extra/systemd/user/atriumd.service.d/override.conf",
        "extra/systemd/user/atriumd.service",
        "extra/systemd/user/service.d/override.conf",
        "extra/systemd/user/atriumd.service.upholds/evil.service",
        "unit-path-override/atriumd.service.d/override.conf",
        "cfg-a/systemd/user/atriumd.service.d/override.conf",
        "cfg-b/systemd/user/atriumd.service.wants/evil.service",
        "data-a/systemd/user/atriumd.service.d/override.conf",
    ] {
        let path = text(&root.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
    }
    rig.stop(true).await;
}

/// A command that fails (missing, error, timeout) leaves the defaults
/// protected, and the daemon starts.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_failing_unit_paths_command_keeps_the_defaults() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    rig.boot(|options| {
        options.xdg_config_home = None;
        options.unit_paths_runner = Some(std::sync::Arc::new(|| {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        }));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    let path = text(&home.join(".config/systemd/user/atriumd.service.d/override.conf"));
    assert_self_denied(&script, &writes(&path, &path), "default").await;
    rig.stop(true).await;
}

/// `run`, again while a script just written is "text file busy" (another test
/// thread forked holding its write fd).
#[cfg(target_os = "linux")]
fn retry_busy(run: impl Fn() -> std::io::Result<Vec<u8>>) -> std::io::Result<Vec<u8>> {
    let started = std::time::Instant::now();
    loop {
        match run() {
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && started.elapsed() < common::SOON =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => break other,
        }
    }
}

/// A unit-paths command that outlasts its timeout (a fake that sleeps) does
/// not hold the daemon up past the bound, and the defaults stay protected.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_slow_unit_paths_command_does_not_hold_the_daemon_up() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    let script = rig.folder.path().join("slow.sh");
    // Far longer than the limit below: a start under that didn't wait for it.
    std::fs::write(&script, "#!/bin/sh\nexec sleep 300\n").expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let timed_out = std::sync::Arc::new(AtomicBool::new(false));
    let started = std::time::Instant::now();
    rig.boot(|options| {
        let script = script.clone();
        let timed_out = timed_out.clone();
        options.xdg_config_home = None;
        options.unit_paths_runner = Some(std::sync::Arc::new(move || {
            let answer = retry_busy(|| {
                atrium_host::lifecycle::run_unit_paths_command(
                    script.as_os_str(),
                    &[],
                    std::time::Duration::from_millis(300),
                )
            });
            let late = matches!(&answer, Err(e) if e.kind() == std::io::ErrorKind::TimedOut);
            timed_out.store(late, Ordering::SeqCst);
            answer
        }));
    })
    .await;
    let took = started.elapsed();
    assert!(took < 2 * common::SOON, "{took:?}");
    assert!(timed_out.load(Ordering::SeqCst), "it didn't time out");
    let script = session(&mut rig, Preset::FullAccess).await;
    let path = text(&home.join(".config/systemd/user/atriumd.service.d/override.conf"));
    assert_self_denied(&script, &writes(&path, &path), "default").await;
    // The manager was there but didn't answer in time: fail closed (round 3).
    assert_write_gap(&mut rig, &script, &home).await;
    rig.stop(true).await;
}

/// Every non-Read target is Unread (an `AnyTarget` write gap): a
/// non-rememberable Ask with the notice in a Home thread of the same daemon.
/// A FullAccess thread (`full`) runs it (D-P003, D-P005), so only Home shows
/// the gap.
#[cfg(target_os = "linux")]
async fn assert_write_gap(rig: &mut Rig, full: &Script, home: &Path) {
    let a = file_tool("Write", &text(&home.join("proj/a.txt")));
    let decision = full.config.gate.check(&a).await;
    assert_eq!(decision, GateDecision::Allow, "FullAccess");
    let script = session(rig, Preset::Home).await;
    match script.config.gate.check(&a).await {
        GateDecision::Ask { ticket } => {
            assert!(!ticket.rememberable, "{ticket:?}");
            assert!(ticket.unread.is_some(), "{ticket:?}");
        }
        other => panic!("a gap should ask, got {other:?}"),
    }
}

/// No gap: an ordinary write runs under FullAccess (`full`), and in a Home
/// thread of the same daemon it is a rememberable ask, read in full.
#[cfg(target_os = "linux")]
async fn assert_no_write_gap(rig: &mut Rig, full: &Script, home: &Path) {
    let a = file_tool("Write", &text(&home.join("proj/a.txt")));
    let decision = full.config.gate.check(&a).await;
    assert_eq!(decision, GateDecision::Allow, "FullAccess");
    let script = session(rig, Preset::Home).await;
    assert_rememberable(&script, home, "no gap").await;
}

/// M1-64 round 3, finding 1: a manager whose answer is over the output cap
/// (1 MiB) fails closed, and its manager-only folder isn't silently left
/// unprotected: every non-Read target is a non-rememberable Ask, except
/// under FullAccess (D-P005), until a discovery succeeds.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_oversized_manager_answer_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let script = rig.folder.path().join("big.sh");
    let manager_only = rig.folder.path().join("manager-only/systemd/user");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '{} '\nyes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c 2000000\n",
            manager_only.display()
        ),
    )
    .expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
    rig.boot(|options| {
        let script = script.clone();
        options.unit_paths_runner = Some(std::sync::Arc::new(move || {
            // A timeout or a busy script would make the gap too, whatever
            // happens to the long answer.
            retry_busy(|| {
                atrium_host::lifecycle::run_unit_paths_command(
                    script.as_os_str(),
                    &[],
                    common::SOON,
                )
            })
        }));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_write_gap(&mut rig, &script, &home).await;
    rig.stop(true).await;
}

/// No user manager (no `systemctl`, no bus, nothing said) is not a failure:
/// nothing can load a unit, and ordinary writes are unchanged.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn no_user_manager_is_not_a_gap() {
    for kind in [
        std::io::ErrorKind::NotFound,
        std::io::ErrorKind::NotConnected,
    ] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        rig.boot(|options| {
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Err(std::io::Error::from(kind))));
        })
        .await;
        let script = session(&mut rig, Preset::FullAccess).await;
        assert_no_write_gap(&mut rig, &script, &home).await;
        rig.stop(true).await;
    }
}

/// M1-64 round 3, finding 2: a prefix with `..` in a part that is missing at
/// startup is normalized the way the gate resolves a write, so a write once
/// the folders exist (`/base/units/..`) matches.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_unit_folder_with_dot_dot_that_is_missing_at_startup_is_protected() {
    let mut rig = Rig::in_folder(common::folder());
    let root = rig.folder.path().to_owned();
    let base = root.join("base");
    std::fs::create_dir_all(&base).expect("base");
    // `base/new` is missing, so `base/new/../units` can't be canonicalized.
    let answer = format!("{}/new/../units\n", base.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    std::fs::create_dir_all(base.join("new")).expect("new");
    std::fs::create_dir_all(base.join("units")).expect("units");
    let script = session(&mut rig, Preset::FullAccess).await;
    for rel in [
        "units/atriumd.service",
        "units/other.service",
        "new/../units/atriumd.service.d/x.conf",
    ] {
        let path = text(&base.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
    }
    rig.stop(true).await;
}

/// M1 gate round 3, finding 8: the user manager's system unit folders
/// (root-owned `/usr/lib/systemd/user`, `/etc/systemd/user`, `/nix/store`)
/// are protected whole by path prefix and never listed (D-234), so they can't
/// make every write in every thread an unreadable gap. Here a read-only
/// folder (`0555`, as a root-owned one is for the user) stands in for one,
/// with a `0000` one inside whose own folders can't be resolved: that one
/// can't be established, so it fails closed (below).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn unwritable_system_unit_folders_do_not_break_ordinary_writes() {
    use std::os::unix::fs::PermissionsExt;
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let root = rig.folder.path().join("sys");
        let locked = root.join("locked");
        std::fs::create_dir_all(locked.join("systemd/user")).expect("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).expect("mode");
        let answer = format!(
            "{0}/locked/systemd/user\n{0}/missing-in-locked/systemd/user\n",
            root.display()
        );
        let xdg = format!("{}/locked", root.display());
        rig.boot(|options| {
            let answer = answer.clone();
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
            options.xdg_config_dirs = Some(xdg.clone().into());
            options.xdg_data_dirs = Some(xdg.clone().into());
        })
        .await;
        let script = session(&mut rig, preset).await;
        let a = file_tool("Write", &text(&home.join("proj/a.txt")));
        if preset == Preset::FullAccess {
            let decision = script.config.gate.check(&a).await;
            assert_eq!(decision, GateDecision::Allow, "{preset:?}: {a:?}");
        } else {
            assert_rememberable(&script, &home, "unwritable system unit folders").await;
        }
        // The protection of the user's own places is unchanged.
        let path = text(&home.join(".config/systemd/user/atriumd.service.d/override.conf"));
        assert_self_denied(&script, &writes(&path, &path), "default").await;
        // And so is what is in the unreadable and the missing ones.
        for rel in [
            "locked/systemd/user/atriumd.service",
            "locked/systemd/user/other.service",
            "missing-in-locked/systemd/user/service.d/x.conf",
        ] {
            let path = text(&root.join(rel));
            assert_self_denied(&script, &writes(&path, &path), rel).await;
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("mode");
        rig.stop(true).await;
    }
}

/// Every gated way of changing `path` itself, beyond [`writes`]: a mode
/// change, a rename away, a recursive removal.
#[cfg(target_os = "linux")]
fn changes(path: &str) -> Vec<ToolCheck> {
    let mut checks = writes(path, path);
    checks.push(shell(&format!("chmod 755 {path}")));
    checks.push(shell(&format!("chmod -R u+rwx {path}")));
    checks.push(shell(&format!("mv {path} {path}.moved")));
    // (`rm` is in `writes`; `rm -rf` is refused too, by another rule first.)
    checks
}

/// M1-64 round 5 (D-237): a unit folder behind a folder that denies the
/// search (a root-owned `0700` one, or here a `0000` one) is protected
/// without listing and without a gap: its normalized spelling and the
/// blocking folder are prefixes. A gated write under the spelling, and a
/// chmod, rename or removal of the blocker, are HardDeny; ordinary writes
/// stay Allow (FullAccess) and rememberable (Home).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_unit_folder_behind_a_blocking_folder_is_protected_without_a_gap() {
    use std::os::unix::fs::PermissionsExt;
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let container = rig.folder.path().join("container");
        let blocker = container.join("foreign");
        std::fs::create_dir_all(blocker.join("units")).expect("units");
        std::fs::set_permissions(&blocker, std::fs::Permissions::from_mode(0o000)).expect("mode");
        let answer = format!("{}/./foreign/../foreign/units\n", container.display());
        rig.boot(|options| {
            let answer = answer.clone();
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
        })
        .await;
        let script = session(&mut rig, preset).await;
        let a = file_tool("Write", &text(&home.join("proj/a.txt")));
        if preset == Preset::FullAccess {
            assert_eq!(script.config.gate.check(&a).await, GateDecision::Allow);
        } else {
            assert_rememberable(&script, &home, "a blocked unit folder").await;
        }
        for path in [
            text(&blocker),
            text(&blocker.join("units/atriumd.service")),
            text(&blocker.join("units/other.service")),
        ] {
            assert_self_denied(&script, &changes(&path), &path).await;
        }
        std::fs::set_permissions(&blocker, std::fs::Permissions::from_mode(0o755)).expect("mode");
        rig.stop(true).await;
    }
}

/// The review's link case: the walk follows the link, so the blocker is the
/// real `0000` folder the link leads to, not the folder the link is in.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_blocker_behind_a_link_is_the_real_folder() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    let real = root.join("other/real0000");
    std::fs::create_dir_all(real.join("units")).expect("real");
    std::fs::create_dir_all(root.join("base")).expect("base");
    std::os::unix::fs::symlink(&real, root.join("base/link")).expect("link");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o000)).expect("mode");
    let answer = format!("{}/base/link/units\n", root.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    for path in [
        text(&real),
        text(&root.join("base/link/units/atriumd.service")),
    ] {
        assert_self_denied(&script, &changes(&path), &path).await;
    }
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("mode");
    rig.stop(true).await;
}

/// M1-64 round 6 (D-238, Codex round 5 finding 1): every symbolic link met
/// while resolving a unit path is protected, so replacing an ancestor link
/// can't redirect the folder. The review's sequence: `link -> /real`,
/// `/real/locked` untraversable, the manager reports `base/link/locked/units`;
/// `rm base/link`, `mv`, `ln -sf` and a write on the link are HardDeny.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_ancestor_link_of_a_blocked_unit_path_is_protected() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    let real = root.join("other/real");
    std::fs::create_dir_all(real.join("locked/units")).expect("real");
    std::fs::create_dir_all(root.join("base")).expect("base");
    std::os::unix::fs::symlink(&real, root.join("base/link")).expect("link");
    std::fs::set_permissions(real.join("locked"), std::fs::Permissions::from_mode(0o000))
        .expect("mode");
    let answer = format!("{}/base/link/locked/units\n", root.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    let link = text(&root.join("base/link"));
    assert_self_denied(&script, &changes(&link), &link).await;
    std::fs::set_permissions(real.join("locked"), std::fs::Permissions::from_mode(0o755))
        .expect("mode");
    rig.stop(true).await;
}

/// The same for resolvable paths: an ancestor link, and each link of a
/// target chain (`chain -> link1 -> real/units`), are protected; ordinary
/// writes stay Allow.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_link_on_a_resolved_unit_path_is_protected() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    let (base, other) = (root.join("base"), root.join("other"));
    std::fs::create_dir_all(other.join("real/units")).expect("real");
    std::fs::create_dir_all(other.join("real2/units2")).expect("real2");
    std::fs::create_dir_all(&base).expect("base");
    std::os::unix::fs::symlink(other.join("real"), base.join("link")).expect("link");
    std::os::unix::fs::symlink(other.join("real2"), base.join("link1")).expect("link1");
    std::os::unix::fs::symlink(base.join("link1"), base.join("chain")).expect("chain");
    // The unit folder itself is a link to a link.
    std::os::unix::fs::symlink(other.join("real2/units2"), base.join("leaf")).expect("leaf");
    std::os::unix::fs::symlink(base.join("leaf"), base.join("leaf2")).expect("leaf2");
    let answer = format!(
        "{0}/link/units\n{0}/chain/units2\n{0}/leaf2\n",
        base.display()
    );
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    for name in ["link", "chain", "link1", "leaf", "leaf2"] {
        let link = text(&base.join(name));
        assert_self_denied(&script, &changes(&link), name).await;
    }
    rig.stop(true).await;
}

/// M1-64 round 7 (D-239, Codex round 6 finding 1): the first missing
/// component of a unit path is protected too, so an agent can't create it as
/// a link elsewhere: `ln -s /alternate base/new`, `mkdir base/new` and a
/// write are HardDeny. Ordinary writes stay Allow.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_first_missing_component_of_a_unit_path_cannot_be_created() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    std::fs::create_dir_all(root.join("base")).expect("base");
    std::fs::create_dir_all(root.join("alternate")).expect("alternate");
    let answer = format!("{}/base/new/deeper/units\n", root.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    let new = text(&root.join("base/new"));
    let alternate = text(&root.join("alternate"));
    let checks = vec![
        shell(&format!("ln -s {alternate} {new}")),
        shell(&format!("ln -sfn {alternate} {new}")),
        shell(&format!("mkdir {new}")),
        shell(&format!("mkdir -p {new}/deeper/units")),
        shell(&format!("mv x {new}")),
        file_tool("Write", &new),
    ];
    assert_self_denied(&script, &checks, "the first missing component").await;
    // A sibling in the same folder is an ordinary path.
    let sibling = file_tool("Write", &text(&root.join("base/other.txt")));
    assert_eq!(
        script.config.gate.check(&sibling).await,
        GateDecision::Allow
    );
    rig.stop(true).await;
}

/// M1-64 round 7 (D-239, finding 2): in a manager-only unit folder, links
/// among `atriumd.service`, the entries of `atriumd.service.d/` and of
/// `service.d/` are protected with their targets, as the default folders'
/// are. A link to another service's unit is out of scope (Allow).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn atriumd_config_links_in_any_unit_folder_are_protected_with_their_targets() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    for name in [
        "override.conf",
        "other.conf",
        "type.conf",
        "main.service",
        "x.service",
    ] {
        std::fs::write(home.join("proj").join(name), "x").expect("target");
    }
    let units = rig.folder.path().join("manager-only/units");
    std::fs::create_dir_all(units.join("atriumd.service.d")).expect("drop-ins");
    std::fs::create_dir_all(units.join("service.d")).expect("type drop-ins");
    let link = |target: &str, at: PathBuf| {
        std::os::unix::fs::symlink(home.join("proj").join(target), at).expect("link");
    };
    link(
        "override.conf",
        units.join("atriumd.service.d/override.conf"),
    );
    link("other.conf", units.join("atriumd.service.d/zz.conf"));
    link("type.conf", units.join("service.d/type.conf"));
    link("main.service", units.join("atriumd.service"));
    link("x.service", units.join("x.service"));
    let answer = format!("{}\n", units.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    for name in ["override.conf", "other.conf", "type.conf", "main.service"] {
        let target = text(&home.join("proj").join(name));
        assert_self_denied(&script, &writes(&target, &target), name).await;
    }
    assert_no_write_gap(&mut rig, &script, &home).await;
    // Another service's unit is outside the promise.
    let x = file_tool("Write", &text(&home.join("proj/x.service")));
    assert_eq!(script.config.gate.check(&x).await, GateDecision::Allow);
    rig.stop(true).await;
}

/// M1-64 round 8 (Codex round 7 finding 1): a config link whose target has a
/// missing component (`proj/new` here) protects that component too, so
/// `ln -s /alternate proj/new` and a later write under it are HardDeny.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_missing_component_on_a_config_links_target_cannot_be_created() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    std::fs::create_dir_all(root.join("alternate")).expect("alternate");
    let units = root.join("manager-only/units");
    std::fs::create_dir_all(units.join("atriumd.service.d")).expect("drop-ins");
    std::os::unix::fs::symlink(
        home.join("proj/new/override.conf"),
        units.join("atriumd.service.d/override.conf"),
    )
    .expect("dangling link");
    let answer = format!("{}\n", units.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    let new = text(&home.join("proj/new"));
    let alternate = text(&root.join("alternate"));
    let checks = vec![
        shell(&format!("ln -s {alternate} {new}")),
        shell(&format!("mkdir {new}")),
        file_tool("Write", &text(&home.join("proj/new/override.conf"))),
    ];
    assert_self_denied(&script, &checks, "a config target's missing component").await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    rig.stop(true).await;
}

/// Round 8, finding 2: an entry whose metadata can't be read (a readable but
/// unsearchable drop-in folder) is not "no link": it raises the gap.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn entries_that_cannot_be_inspected_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let units = rig.folder.path().join("manager-only/units");
    let dropins = units.join("atriumd.service.d");
    std::fs::create_dir_all(&dropins).expect("drop-ins");
    std::os::unix::fs::symlink(home.join("proj/a.txt"), dropins.join("override.conf"))
        .expect("link");
    // Readable (names can be listed) but not searchable (entries can't be
    // inspected).
    std::fs::set_permissions(&dropins, std::fs::Permissions::from_mode(0o444)).expect("mode");
    let answer = format!("{}\n", units.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_write_gap(&mut rig, &script, &home).await;
    std::fs::set_permissions(&dropins, std::fs::Permissions::from_mode(0o755)).expect("mode");
    rig.stop(true).await;
}

/// The config entries that can't be read fail closed with the gap: an
/// unreadable `service.d/`, and one with too many entries.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn unreadable_or_oversized_config_folders_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    for oversized in [false, true] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let units = rig.folder.path().join("manager-only/units");
        let dropins = units.join("service.d");
        std::fs::create_dir_all(&dropins).expect("drop-ins");
        if oversized {
            for i in 0..1100 {
                std::fs::write(dropins.join(format!("{i}.conf")), "").expect("entry");
            }
        } else {
            std::fs::set_permissions(&dropins, std::fs::Permissions::from_mode(0o000))
                .expect("mode");
        }
        let answer = format!("{}\n", units.display());
        rig.boot(|options| {
            let answer = answer.clone();
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
        })
        .await;
        let script = session(&mut rig, Preset::FullAccess).await;
        assert_write_gap(&mut rig, &script, &home).await;
        std::fs::set_permissions(&dropins, std::fs::Permissions::from_mode(0o755)).expect("mode");
        rig.stop(true).await;
    }
}

/// A blocker that can't be identified (a link loop) is the only unresolvable
/// case that raises the gap.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_link_loop_in_a_unit_path_fails_closed() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    std::os::unix::fs::symlink(root.join("loop"), root.join("loop")).expect("loop");
    let answer = format!("{}/loop/units\n", root.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_write_gap(&mut rig, &script, &home).await;
    rig.stop(true).await;
}

/// D-237: what discovery depends on is protected: the user manager's runtime
/// folder and its bus socket, whether or not they exist here.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_managers_runtime_folder_and_bus_are_protected() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    rig.boot(|_| {}).await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    let uid = rustix::process::geteuid().as_raw();
    for rel in ["systemd", "bus", "systemd/private"] {
        let path = format!("/run/user/{uid}/{rel}");
        assert_self_denied(&script, &changes(&path), &path).await;
    }
    rig.stop(true).await;
}

/// The same with a unit folder holding 17 000 entries (more than the gate's
/// whole listing budget): ordinary writes stay allowed and rememberable, and
/// everything in it, and in a small one, is protected.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_huge_unit_folder_does_not_exhaust_the_listing_budget() {
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let root = rig.folder.path().to_owned();
        let big = root.join("big/systemd/user");
        std::fs::create_dir_all(&big).expect("big");
        for k in 0..17_000 {
            std::fs::File::create(big.join(format!("u{k:05}.service"))).expect("a unit");
        }
        std::fs::create_dir_all(root.join("small/systemd/user")).expect("small");
        let answer = format!(
            "{0}/big/systemd/user\n{0}/small/systemd/user\n",
            root.display()
        );
        rig.boot(|options| {
            let answer = answer.clone();
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
        })
        .await;
        let script = session(&mut rig, preset).await;
        let a = file_tool("Write", &text(&home.join("proj/a.txt")));
        if preset == Preset::FullAccess {
            let decision = script.config.gate.check(&a).await;
            assert_eq!(decision, GateDecision::Allow, "{preset:?}: {a:?}");
        } else {
            assert_rememberable(&script, &home, "a huge unit folder").await;
        }
        let path = text(&root.join("small/systemd/user/atriumd.service.d/override.conf"));
        assert_self_denied(&script, &writes(&path, &path), "small writable folder").await;
        // A folder is never left out, however large.
        for rel in [
            "big/systemd/user/other.service",
            "big/systemd/user/atriumd.service",
            "big/systemd/user/atriumd.service.d/override.conf",
            "big/systemd/user/service.d/override.conf",
        ] {
            let path = text(&root.join(rel));
            assert_self_denied(&script, &writes(&path, &path), rel).await;
        }
        rig.stop(true).await;
    }
}

/// M1-64 round 2b (review finding 3): padding a unit folder after startup
/// changes nothing, since it is never listed: ordinary writes stay allowed
/// and everything in it stays protected.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn padding_a_unit_folder_after_startup_changes_nothing() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    let padded = root.join("padded/systemd/user");
    std::fs::create_dir_all(&padded).expect("padded");
    let answer = format!("{}/padded/systemd/user\n", root.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    for k in 0..17_000 {
        std::fs::File::create(padded.join(format!("p{k:05}.service"))).expect("a unit");
    }
    assert_no_write_gap(&mut rig, &script, &home).await;
    for rel in [
        "atriumd.service",
        "atriumd.service.d/override.conf",
        "service.d/override.conf",
        "p00001.service",
    ] {
        let path = text(&padded.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
    }
    rig.stop(true).await;
}

/// Review finding 1: permissions changed around startup don't matter. A
/// folder that is read-only at start, or made writable again after it, is
/// protected the same.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_unit_folders_permissions_changing_after_startup_change_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let mut rig = Rig::in_folder(common::folder());
    let root = rig.folder.path().to_owned();
    let unit = root.join("mine/systemd/user");
    std::fs::create_dir_all(unit.join("service.d")).expect("folder");
    std::fs::set_permissions(&unit, std::fs::Permissions::from_mode(0o555)).expect("mode");
    let answer = format!("{}\n", unit.display());
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    std::fs::set_permissions(&unit, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let script = session(&mut rig, Preset::FullAccess).await;
    for rel in [
        "atriumd.service",
        "service.d/override.conf",
        "unrelated.service",
    ] {
        let path = text(&unit.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
    }
    rig.stop(true).await;
}

/// Review finding 2: entries past the old 64-path limit keep their
/// protection, and so do the 1025th and later: there is no cap (D-234, 2c).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_65th_and_the_1025th_and_later_unit_paths_are_protected() {
    let mut rig = Rig::in_folder(common::folder());
    let home = rig.home.clone();
    std::fs::create_dir_all(home.join("proj")).expect("proj");
    std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
    let root = rig.folder.path().to_owned();
    let answer: String = (0..1100)
        .map(|k| format!("{}/m{k}/systemd/user\n", root.display()))
        .collect();
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    let script = session(&mut rig, Preset::FullAccess).await;
    assert_no_write_gap(&mut rig, &script, &home).await;
    // 1025 and more: past what D-234's first design cut off.
    for k in [0, 64, 1023, 1024, 1099] {
        let path = text(&root.join(format!("m{k}/systemd/user/atriumd.service")));
        assert_self_denied(&script, &writes(&path, &path), &path).await;
    }
    rig.stop(true).await;
}

/// Review finding 3: a small, or missing, unit folder under an ancestor
/// holding 17 000 entries doesn't make ordinary writes a gap, in FullAccess
/// and in Home, and stays protected.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_unit_folder_under_a_huge_ancestor_does_not_break_ordinary_writes() {
    for preset in [Preset::FullAccess, Preset::Home] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let root = rig.folder.path().to_owned();
        let huge = root.join("huge");
        std::fs::create_dir_all(huge.join("small/systemd/user")).expect("small");
        for k in 0..17_000 {
            std::fs::File::create(huge.join(format!("e{k:05}"))).expect("an entry");
        }
        let answer = format!(
            "{0}/huge/small/systemd/user\n{0}/huge/missing/systemd/user\n",
            root.display()
        );
        rig.boot(|options| {
            let answer = answer.clone();
            options.unit_paths_runner =
                Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
        })
        .await;
        let script = session(&mut rig, preset).await;
        let a = file_tool("Write", &text(&home.join("proj/a.txt")));
        if preset == Preset::FullAccess {
            assert_eq!(script.config.gate.check(&a).await, GateDecision::Allow);
        } else {
            assert_rememberable(&script, &home, "a unit folder under a huge ancestor").await;
        }
        for rel in [
            "huge/small/systemd/user/atriumd.service",
            "huge/missing/systemd/user/atriumd.service.d/x.conf",
        ] {
            let path = text(&root.join(rel));
            assert_self_denied(&script, &writes(&path, &path), rel).await;
        }
        rig.stop(true).await;
    }
}

/// M1-64 round 4, finding 2: the stored prefix is what the gate's own
/// resolver makes of the reported path, so a write resolved later matches,
/// whatever links and `..` the path had. Folders are created after startup.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn prefixes_through_dangling_links_match_writes_resolved_later() {
    let mut rig = Rig::in_folder(common::folder());
    let root = rig.folder.path().to_owned();
    let (base, other) = (root.join("base"), root.join("other"));
    std::fs::create_dir_all(&base).expect("base");
    std::fs::create_dir_all(&other).expect("other");
    // `base/link` dangles to `other/missing`; `base/link2` to `other/missing2`.
    std::os::unix::fs::symlink(other.join("missing"), base.join("link")).expect("link");
    std::os::unix::fs::symlink(other.join("missing2"), base.join("link2")).expect("link2");
    // A link that works, to a folder whose `units` is missing.
    std::fs::create_dir_all(other.join("real")).expect("real");
    std::os::unix::fs::symlink(other.join("real"), base.join("good")).expect("good");
    let answer = format!(
        "{0}/link/units\n{0}/link2/../units2\n{0}/good/units3\n",
        base.display()
    );
    rig.boot(|options| {
        let answer = answer.clone();
        options.unit_paths_runner =
            Some(std::sync::Arc::new(move || Ok(answer.clone().into_bytes())));
    })
    .await;
    // Created later.
    std::fs::create_dir_all(other.join("missing/units")).expect("units");
    std::fs::create_dir_all(other.join("missing2")).expect("missing2");
    std::fs::create_dir_all(other.join("units2")).expect("units2");
    std::fs::create_dir_all(other.join("real/units3")).expect("units3");
    let script = session(&mut rig, Preset::FullAccess).await;
    for rel in [
        // direct, through the link, and `..` after the link
        "other/missing/units/atriumd.service",
        "base/link/units/atriumd.service",
        "other/units2/atriumd.service",
        "other/real/units3/atriumd.service",
        "base/good/units3/atriumd.service",
    ] {
        let path = text(&root.join(rel));
        assert_self_denied(&script, &writes(&path, &path), rel).await;
    }
    rig.stop(true).await;
}

/// A manager runtime folder present: the fake `systemctl` is asked with the
/// chosen endpoint and its answer protects a manager-only folder; when it
/// fails, every non-Read target is a non-rememberable Ask, except under
/// FullAccess (D-P005). Absent, there is
/// no manager and no gap (round 4, finding 1).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_manager_endpoint_is_chosen_and_a_failing_present_manager_is_a_gap() {
    use std::os::unix::fs::PermissionsExt;
    let uid = rustix::process::geteuid().as_raw();
    for case in ["answers", "fails", "absent"] {
        let mut rig = Rig::in_folder(common::folder());
        let home = rig.home.clone();
        std::fs::create_dir_all(home.join("proj")).expect("proj");
        std::fs::write(home.join("proj/a.txt"), "a").expect("a file to edit");
        let root = rig.folder.path().to_owned();
        let run_root = root.join("run-user");
        std::fs::create_dir_all(run_root.join(uid.to_string())).expect("run");
        if case != "absent" {
            std::fs::create_dir_all(run_root.join(uid.to_string()).join("systemd"))
                .expect("manager folder");
        }
        let manager_only = root.join("manager-only/systemd/user");
        let body = if case == "fails" {
            "#!/bin/sh\nexit 1\n".to_owned()
        } else {
            // Answers only when asked at the chosen endpoint.
            format!(
                "#!/bin/sh\nif [ \"$DBUS_SESSION_BUS_ADDRESS\" = \"unix:path={}/bus\" ]; then echo {}; else exit 1; fi\n",
                run_root.join(uid.to_string()).display(),
                manager_only.display()
            )
        };
        let fake = root.join("systemctl");
        std::fs::write(&fake, body).expect("script");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("mode");
        rig.boot(|options| {
            let fake = fake.clone();
            let run_root = run_root.clone();
            options.unit_paths_runner = Some(std::sync::Arc::new(move || {
                retry_busy(|| {
                    atrium_host::lifecycle::query_user_manager(
                        &run_root,
                        uid,
                        Some(&fake),
                        common::SOON,
                    )
                })
            }));
        })
        .await;
        let script = session(&mut rig, Preset::FullAccess).await;
        match case {
            "answers" => {
                let path = text(&manager_only.join("atriumd.service"));
                assert_self_denied(&script, &writes(&path, &path), case).await;
                assert_no_write_gap(&mut rig, &script, &home).await;
            }
            "fails" => assert_write_gap(&mut rig, &script, &home).await,
            _ => {
                assert_no_write_gap(&mut rig, &script, &home).await;
            }
        }
        rig.stop(true).await;
    }
}
