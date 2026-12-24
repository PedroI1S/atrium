#![doc = "Inspects Codex configuration files and active profile into ConfigSource entries."]

use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use atrium_protocol::policy::{ConfigSource, ConfigSourceKind, EnforcementReason, ReasonCode};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Result of inspecting the Codex configuration sources for a session.
#[derive(Debug, Clone, Default)]
pub struct Inspection {
    pub sources: Vec<ConfigSource>,
    pub reasons: Vec<EnforcementReason>,
    pub active_profile: Option<String>,
    /// Codex loads execpolicy `.rules` files (or a rules folder it can't
    /// read). An `allow` prefix rule runs matching commands without an
    /// approval request (`fixtures/agents/codex/x3-rules`).
    pub exec_rules: bool,
    /// The user's Codex configuration (a `config.toml` layer, the active
    /// profile, or a `-c` / `--config` override) sets
    /// `model_reasoning_summary`.
    pub reasoning_summary_set: bool,
}

/// The configuration key that chooses Codex's reasoning summaries.
const SUMMARY_KEY: &str = "model_reasoning_summary";

/// The largest configuration file that is read; a larger one counts as one
/// that can't be read. Real ones are a few KB.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

impl Inspection {
    /// The `summary` to send with `turn/start`: "auto", unless the user's
    /// Codex configuration sets one, which then stays in charge.
    pub fn turn_summary(&self) -> Option<&'static str> {
        (!self.reasoning_summary_set).then_some("auto")
    }

    /// Hooks outside Atrium may run: a hooks file with entries, a config or
    /// profile that enables hooks, or a plugin that ships hooks.
    pub fn external_hooks(&self) -> bool {
        self.reasons
            .iter()
            .any(|r| r.code == ReasonCode::ExternalHooks)
    }
}

/// Inputs to configuration inspection.
#[derive(Debug, Clone, Copy)]
pub struct InspectInput<'a> {
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub profile: Option<&'a str>,
    pub args: &'a [String],
    /// Overrides the user Codex home directory (`None` reads `CODEX_HOME` or
    /// the `.codex` directory under `HOME`; `Some("")` disables user lookup).
    pub user_dir: Option<&'a str>,
    /// Overrides the system Codex folder (`None` = [`DEFAULT_SYSTEM_DIR`]).
    /// Tests point it at a temp folder so they never read the real one.
    pub system_dir: Option<&'a Path>,
}

/// Codex's system-wide folder on macOS and Linux: `config.toml`,
/// `hooks.json`, `requirements.toml` and `rules/` (Codex's hooks
/// documentation, "Where Codex looks for hooks").
pub const DEFAULT_SYSTEM_DIR: &str = "/etc/codex";

/// What a configuration file is to the inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileRole {
    /// A `config.toml` layer: profiles, plugins and inline `[hooks]`.
    Config,
    /// A `hooks.json` file.
    Hooks,
    /// The managed `requirements.toml`: only its `[hooks]` and
    /// `[features].hooks` are read.
    Requirements,
}

/// Inspects Codex configuration files and any active profile.
///
/// Locations, from Codex's hooks and configuration documentation:
/// - the system folder: `config.toml`, `hooks.json`, `requirements.toml`
///   (managed hooks) and `rules/`;
/// - the user folder (`CODEX_HOME`, or `~/.codex`): `config.toml`,
///   `hooks.json`, `rules/` and `plugins/`;
/// - the active profile's `<name>.config.toml` in the user folder, which
///   Codex 0.177 layers on top of the user's `config.toml`, or else its
///   `[profiles.<name>]` table, which older versions read;
/// - project layers: Codex "checks `.codex` directories from the project
///   root to the working directory". Atrium doesn't know which ancestor
///   Codex takes as the project root, nor which projects are trusted, so
///   every ancestor's `.codex/config.toml` and `.codex/hooks.json` is read
///   (fail closed: at worst it reports a file Codex would skip);
/// - in a linked Git worktree, "a project layer can read hooks from the
///   corresponding directory in the main checkout": those are read too.
///
/// `rules/` and `plugins/` are inspected in the user folder and in every
/// project layer above (each once), as the config and hooks files are.
pub fn inspect(input: InspectInput<'_>) -> Inspection {
    let mut out = Inspection::default();
    let user_dir = resolve_codex_home(input.env, input.user_dir);
    let cli_profile = cli_profile_override(input.profile, input.args);
    let system_dir = input
        .system_dir
        .map_or_else(|| PathBuf::from(DEFAULT_SYSTEM_DIR), Path::to_path_buf);

    let mut files: Vec<(ConfigSourceKind, FileRole, PathBuf, &'static str)> = vec![
        (
            ConfigSourceKind::ManagedPolicy,
            FileRole::Config,
            system_dir.join("config.toml"),
            "managed",
        ),
        (
            ConfigSourceKind::Hooks,
            FileRole::Hooks,
            system_dir.join("hooks.json"),
            "managed hooks",
        ),
        (
            ConfigSourceKind::ManagedPolicy,
            FileRole::Requirements,
            system_dir.join("requirements.toml"),
            "managed requirements",
        ),
    ];

    if let Some(dir) = &user_dir {
        files.push((
            ConfigSourceKind::UserSettings,
            FileRole::Config,
            dir.join("config.toml"),
            "user",
        ));
        files.push((
            ConfigSourceKind::Hooks,
            FileRole::Hooks,
            dir.join("hooks.json"),
            "user hooks",
        ));
    }

    // Lowest precedence first: the cwd's own layer comes last, so its
    // `profile` wins in `record_profile`.
    let (layers, unresolved_worktree) = project_layers(input.cwd, user_dir.as_deref());
    if let Some(git) = unresolved_worktree {
        // It looks like a linked worktree, but its main checkout, whose
        // `.codex` hooks Codex may load, can't be found (round 1, finding 3).
        let shown = display_path(&git, input.env);
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "linked worktree whose main checkout can't be resolved ({shown}): its project hooks are treated as hooks outside Atrium"
            ),
        });
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Other,
            path: shown,
            sha256: None,
            inspected: false,
        });
    }
    for layer in &layers {
        files.push((
            ConfigSourceKind::ProjectSettings,
            FileRole::Config,
            layer.join("config.toml"),
            "project",
        ));
        files.push((
            ConfigSourceKind::Hooks,
            FileRole::Hooks,
            layer.join("hooks.json"),
            "project hooks",
        ));
    }

    let mut parsed_configs: Vec<(String, toml::Table)> = Vec::new();
    let mut config_profile: Option<String> = None;

    for (kind, role, path, label) in files {
        let shown = display_path(&path, input.env);
        match read_config(&path) {
            Ok(bytes) => {
                let sha = Some(sha256_hex(&bytes));
                if role == FileRole::Hooks {
                    inspect_hooks_file(&mut out, shown, sha, &bytes, label);
                    continue;
                }
                match parse_toml(&bytes) {
                    Some(table) => {
                        if role == FileRole::Config
                            && let Some(p) = table.get("profile").and_then(toml::Value::as_str)
                            && !p.is_empty()
                        {
                            config_profile = Some(p.to_owned());
                        }
                        if has_hooks_feature(&table) {
                            out.reasons.push(EnforcementReason {
                                code: ReasonCode::ExternalHooks,
                                message: format!("{label} config enables Codex hooks ({shown})"),
                            });
                        }
                        out.sources.push(ConfigSource {
                            kind,
                            path: shown.clone(),
                            sha256: sha,
                            inspected: true,
                        });
                        if role == FileRole::Config {
                            parsed_configs.push((shown, table));
                        }
                    }
                    None => {
                        // A config that doesn't parse may declare inline
                        // `[hooks]` or enable them: fail closed (round 1,
                        // finding 1).
                        out.reasons.push(EnforcementReason {
                            code: ReasonCode::ExternalHooks,
                            message: format!(
                                "{label} config doesn't parse ({shown}): treated as hooks outside Atrium"
                            ),
                        });
                        out.sources.push(ConfigSource {
                            kind,
                            path: shown,
                            sha256: sha,
                            inspected: false,
                        });
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => {
                // It exists and can't be read: a hooks file, a config or the
                // requirements may declare hooks. Fail closed.
                out.reasons.push(EnforcementReason {
                    code: ReasonCode::ExternalHooks,
                    message: format!(
                        "{label} can't be read ({shown}): treated as hooks outside Atrium"
                    ),
                });
                out.sources.push(ConfigSource {
                    kind,
                    path: shown,
                    sha256: None,
                    inspected: false,
                });
            }
        }
    }

    out.active_profile = cli_profile.or(config_profile);
    // `-p a -c profile=b` names two, and which one Codex loads depends on its
    // version: both are inspected, so neither hides what the other enables.
    let mut profiles: Vec<String> = out.active_profile.iter().cloned().collect();
    for name in cli_profiles(input.profile, input.args) {
        if !profiles.contains(&name) {
            profiles.push(name);
        }
    }
    let pairs = record_config_pairs(&mut out, input.args, &profiles);
    out.reasoning_summary_set = pairs
        .iter()
        .chain(parsed_configs.iter().map(|(_, table)| table))
        .any(|table| table.contains_key(SUMMARY_KEY));
    let mut upper_layers = Vec::new();
    for name in &profiles {
        let file = read_profile_file(&mut out, name, user_dir.as_deref(), input.env);
        out.reasoning_summary_set |= profile_sets_summary(name, &parsed_configs, &file);
        record_profile(&mut out, name, &parsed_configs, &file);
        if let ProfileFile::Layer(shown, table) = file {
            upper_layers.push((shown, table));
        }
    }
    // Only now: the `[profiles]` tables of a profile's file, if any, name
    // nothing, and those of the pairs are already accounted for.
    parsed_configs.extend(upper_layers);
    parsed_configs.extend(pairs.into_iter().map(|t| ("command line".to_owned(), t)));

    // Rules (.rules) and plugins folders are outside Atrium's parser and may
    // alter provider gating (`prefix_rule` allow-prefixes, plugin MCP/hooks).
    let mut rules_dirs: Vec<PathBuf> = vec![system_dir.join("rules")];
    let mut plugin_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = &user_dir {
        rules_dirs.push(dir.join("rules"));
        plugin_dirs.push(dir.join("plugins"));
    }
    // Every project layer is inspected as the user's is. The user folder is
    // never a layer (`project_layers`), so a Home thread reads it once; the
    // set also guards any other repeat.
    for layer in &layers {
        rules_dirs.push(layer.join("rules"));
        plugin_dirs.push(layer.join("plugins"));
    }
    let mut seen = std::collections::HashSet::new();
    rules_dirs.retain(|dir| seen.insert(dir.clone()));
    let mut seen = std::collections::HashSet::new();
    plugin_dirs.retain(|dir| seen.insert(dir.clone()));

    for rdir in rules_dirs {
        inspect_rules_dir(&mut out, &rdir, input.env);
    }
    for pdir in plugin_dirs {
        inspect_plugins_dir(&mut out, &pdir, input.env);
    }
    record_config_plugins(&mut out, &parsed_configs);

    out
}

/// The `.codex` folders of the cwd's project layers, outermost first, and in
/// a linked Git worktree the corresponding folders of the main checkout
/// (each just before the worktree's own). The user folder is not a project
/// layer: it is read once, as the user's. The second value is the `.git`
/// file of a worktree whose main checkout can't be resolved, if any.
fn project_layers(cwd: &Path, user_dir: Option<&Path>) -> (Vec<PathBuf>, Option<PathBuf>) {
    let (linked, unresolved) = match linked_worktree(cwd) {
        Worktree::Linked { root, main } => (Some((root, main)), None),
        Worktree::Unresolved(git) => (None, Some(git)),
        Worktree::NotLinked => (None, None),
    };
    let mut dirs: Vec<&Path> = cwd.ancestors().collect();
    dirs.reverse();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let mut candidates = Vec::with_capacity(2);
        if let Some((root, main)) = &linked
            && let Ok(rel) = dir.strip_prefix(root)
        {
            candidates.push(main.join(rel).join(".codex"));
        }
        candidates.push(dir.join(".codex"));
        for layer in candidates {
            if Some(layer.as_path()) == user_dir || !seen.insert(layer.clone()) {
                continue;
            }
            out.push(layer);
        }
    }
    (out, unresolved)
}

/// What the cwd's nearest `.git` says about a main checkout to read.
#[derive(Debug, PartialEq, Eq)]
enum Worktree {
    /// No `.git` above the cwd; a `.git` folder (a main checkout); a `.git`
    /// file whose git folder has no `commondir` (a submodule or a separate
    /// git folder); or a worktree of a bare repository. No main checkout.
    NotLinked,
    /// A linked worktree: its root and the main checkout's root.
    Linked { root: PathBuf, main: PathBuf },
    /// Something at `.git` (this path) that looks like a linked worktree
    /// but can't be resolved: the `.git` file or its git folder can't be
    /// read, it has no `gitdir:` line, or `commondir` can't be read or
    /// doesn't lead to a folder.
    Unresolved(PathBuf),
}

/// Git writes a linked worktree's `.git` as a file,
/// `gitdir: <repo>/.git/worktrees/<id>`, whose `commondir` names the main
/// `.git` folder (`gitrepository-layout`). A submodule's `.git` file points
/// at `<repo>/.git/modules/<name>`, which has no `commondir`.
fn linked_worktree(cwd: &Path) -> Worktree {
    for dir in cwd.ancestors() {
        let git = dir.join(".git");
        let meta = match fs::metadata(&git) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Worktree::Unresolved(git),
        };
        if meta.is_dir() {
            return Worktree::NotLinked;
        }
        if !meta.is_file() {
            return Worktree::Unresolved(git);
        }
        let Ok(text) = fs::read_to_string(&git) else {
            return Worktree::Unresolved(git);
        };
        let Some(gitdir) = text
            .lines()
            .find_map(|l| l.strip_prefix("gitdir:"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Worktree::Unresolved(git);
        };
        let gitdir = dir.join(gitdir);
        if !gitdir.is_dir() {
            return Worktree::Unresolved(git);
        }
        let common = match fs::read_to_string(gitdir.join("commondir")) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Worktree::NotLinked,
            Err(_) => return Worktree::Unresolved(git),
        };
        let common = common.trim();
        if common.is_empty() {
            return Worktree::Unresolved(git);
        }
        let Ok(common) = fs::canonicalize(gitdir.join(common)) else {
            return Worktree::Unresolved(git);
        };
        if !common.is_dir() {
            return Worktree::Unresolved(git);
        }
        if common.file_name() != Some(std::ffi::OsStr::new(".git")) {
            // A bare repository has no checkout to read.
            return Worktree::NotLinked;
        }
        let Some(main) = common.parent() else {
            return Worktree::Unresolved(git);
        };
        return Worktree::Linked {
            root: dir.to_path_buf(),
            main: main.to_path_buf(),
        };
    }
    Worktree::NotLinked
}

/// Records one `hooks.json`. Only the shape Codex documents (its hooks
/// documentation, "Config shape") and the `x3-hooks` probe wrote counts as
/// understood:
///
/// ```json
/// {"description": "...", "hooks": {"PreToolUse": [{"matcher": "Bash",
///   "hooks": [{"type": "command", "command": "..."}]}]}}
/// ```
///
/// Anything else, and a file that doesn't parse, is `inspected: false` with
/// an `ExternalHooks` reason: hooks in a shape Atrium doesn't parse could be
/// running anything, so `coverage_for` must not claim the gated classes.
fn inspect_hooks_file(
    out: &mut Inspection,
    shown: String,
    sha: Option<String>,
    bytes: &[u8],
    label: &str,
) {
    let shape = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| hook_handlers(&v));
    out.sources.push(ConfigSource {
        kind: ConfigSourceKind::Hooks,
        path: shown.clone(),
        sha256: sha,
        inspected: shape.is_some(),
    });
    match shape {
        Some(0) => {}
        Some(n) => out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "{label} configured outside Atrium ({shown}): {n} handler{}",
                if n == 1 { "" } else { "s" }
            ),
        }),
        None => out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "{label} in a shape Atrium doesn't parse ({shown}): treated as hooks outside Atrium"
            ),
        }),
    }
}

/// The number of hook handlers in a `hooks.json` value of the documented
/// shape, or `None` for any other shape: a top level other than an object
/// with an optional `description` string and an optional `hooks` object;
/// an event whose value isn't an array; a matcher group that isn't an object
/// with a `hooks` array (and a string or absent `matcher`); a handler that
/// isn't an object.
fn hook_handlers(v: &Value) -> Option<usize> {
    let top = v.as_object()?;
    for (key, value) in top {
        match key.as_str() {
            "description" if value.is_string() => {}
            "hooks" => {}
            _ => return None,
        }
    }
    let Some(hooks) = top.get("hooks") else {
        return Some(0);
    };
    let mut handlers = 0;
    for groups in hooks.as_object()?.values() {
        for group in groups.as_array()? {
            let group = group.as_object()?;
            if group.get("matcher").is_some_and(|m| !m.is_string()) {
                return None;
            }
            for handler in group.get("hooks")?.as_array()? {
                if !handler.is_object() {
                    return None;
                }
                handlers += 1;
            }
        }
    }
    Some(handlers)
}

/// Reads one configuration file of at most [`MAX_CONFIG_BYTES`]. A folder, a
/// pipe or a device is an error: reading one could block or never end.
fn read_config(path: &Path) -> std::io::Result<Vec<u8>> {
    use rustix::fs::OFlags;
    use std::os::unix::fs::OpenOptionsExt;
    // Without `NONBLOCK`, opening a pipe waits for a writer. With `NOCTTY`, a
    // terminal at the path doesn't become Atrium's own.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits() as i32)
        .open(path)?;
    // The opened file is checked, not the path, which may lead to something
    // else by now.
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(std::io::Error::other("too large"));
    }
    Ok(bytes)
}

fn parse_toml(bytes: &[u8]) -> Option<toml::Table> {
    let text = std::str::from_utf8(bytes).ok()?;
    text.parse::<toml::Table>().ok()
}

fn has_hooks_feature(table: &toml::Table) -> bool {
    if table
        .get("features")
        .and_then(toml::Value::as_table)
        .and_then(|f| f.get("hooks"))
        .and_then(toml::Value::as_bool)
        == Some(true)
    {
        return true;
    }
    table
        .get("hooks")
        .and_then(toml::Value::as_table)
        .is_some_and(|h| !h.is_empty())
}

fn inspect_rules_dir(out: &mut Inspection, dir: &Path, env: &[(String, String)]) {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(_) => {
            out.exec_rules = true;
            out.sources.push(ConfigSource {
                kind: ConfigSourceKind::Other,
                path: display_path(dir, env),
                sha256: None,
                inspected: false,
            });
            return;
        }
    };
    rules_from_entries(out, dir, entries.map(|e| e.map(|e| e.path())), env);
}

/// The `.rules` files among `entries` of `dir`; an entry that is an error
/// fails closed.
fn rules_from_entries(
    out: &mut Inspection,
    dir: &Path,
    entries: impl Iterator<Item = std::io::Result<PathBuf>>,
    env: &[(String, String)],
) {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut failed = false;
    for entry in entries {
        match entry {
            Ok(p) => {
                if p.extension().and_then(|s| s.to_str()) == Some("rules") {
                    paths.push(p);
                }
            }
            Err(_) => failed = true,
        }
    }
    if failed {
        // An entry that can't be listed may be a `.rules` file: fail closed.
        out.exec_rules = true;
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Other,
            path: display_path(dir, env),
            sha256: None,
            inspected: false,
        });
    }
    paths.sort();
    for path in paths {
        out.exec_rules = true;
        let sha = fs::read(&path).ok().map(|b| sha256_hex(&b));
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Other,
            path: display_path(&path, env),
            sha256: sha,
            inspected: false,
        });
    }
}

fn inspect_plugins_dir(out: &mut Inspection, dir: &Path, env: &[(String, String)]) {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        Err(_) => {
            // Plugins it holds may ship hooks: fail closed, as for an
            // unreadable hooks file.
            let shown = display_path(dir, env);
            out.reasons.push(EnforcementReason {
                code: ReasonCode::ExternalHooks,
                message: format!(
                    "Codex plugins folder can't be read ({shown}): treated as hooks outside Atrium"
                ),
            });
            out.sources.push(ConfigSource {
                kind: ConfigSourceKind::Plugin,
                path: shown,
                sha256: None,
                inspected: false,
            });
            return;
        }
    };
    plugins_from_entries(out, dir, entries.map(|e| e.map(|e| e.path())), env);
}

/// The plugins among `entries` of `dir`; an entry that is an error fails
/// closed.
fn plugins_from_entries(
    out: &mut Inspection,
    dir: &Path,
    entries: impl Iterator<Item = std::io::Result<PathBuf>>,
    env: &[(String, String)],
) {
    let mut subdirs = Vec::new();
    let mut has_files = false;
    let mut failed = false;
    for entry in entries {
        let Ok(path) = entry else {
            failed = true;
            continue;
        };
        if path.is_dir() {
            subdirs.push(path);
        } else if path.is_file() {
            has_files = true;
        }
    }
    if failed {
        // An entry that can't be listed may be a plugin with hooks.
        let shown = display_path(dir, env);
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "Codex plugins folder has an entry that can't be read ({shown}): treated as hooks outside Atrium"
            ),
        });
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Plugin,
            path: shown,
            sha256: None,
            inspected: false,
        });
    }
    subdirs.sort();
    for pdir in subdirs {
        let shown = display_path(&pdir, env);
        let mut sha = None;
        for rel in ["hooks/hooks.json", "hooks.json"] {
            match fs::read(pdir.join(rel)) {
                Ok(bytes) => {
                    sha = Some(sha256_hex(&bytes));
                    out.reasons.push(EnforcementReason {
                        code: ReasonCode::ExternalHooks,
                        message: format!("Codex plugin ships hooks outside Atrium ({shown})"),
                    });
                    break;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(_) => {
                    // It exists and can't be read: it may hold hooks.
                    out.reasons.push(EnforcementReason {
                        code: ReasonCode::ExternalHooks,
                        message: format!(
                            "Codex plugin hooks file can't be read ({shown}): treated as hooks outside Atrium"
                        ),
                    });
                    break;
                }
            }
        }
        if sha.is_none() {
            for rel in [
                ".codex-plugin/plugin.json",
                "plugin.json",
                "manifest.json",
                "config.toml",
            ] {
                if let Ok(bytes) = fs::read(pdir.join(rel)) {
                    sha = Some(sha256_hex(&bytes));
                    break;
                }
            }
        }
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Plugin,
            path: shown,
            sha256: sha,
            inspected: false,
        });
    }
    if has_files
        && out
            .sources
            .iter()
            .all(|s| s.kind != ConfigSourceKind::Plugin)
    {
        out.sources.push(ConfigSource {
            kind: ConfigSourceKind::Plugin,
            path: display_path(dir, env),
            sha256: None,
            inspected: false,
        });
    }
}

/// Records the plugins that the config layers name. A plugin is left out only
/// when every layer that names it has `enabled = false`: otherwise Codex may
/// merge the layers into an enabled plugin with the hooks of all of them.
fn record_config_plugins(out: &mut Inspection, parsed_configs: &[(String, toml::Table)]) {
    let disabled =
        |val: &toml::Value| val.get("enabled").and_then(toml::Value::as_bool) == Some(false);
    let may_run: std::collections::HashSet<&String> = parsed_configs
        .iter()
        .filter_map(|(_, table)| table.get("plugins")?.as_table())
        .flatten()
        .filter(|(_, val)| !disabled(val))
        .map(|(name, _)| name)
        .collect();
    for (shown, table) in parsed_configs {
        let Some(plugins) = table.get("plugins").and_then(toml::Value::as_table) else {
            continue;
        };
        let mut names: Vec<&String> = plugins.keys().collect();
        names.sort();
        for name in names {
            let val = &plugins[name];
            if !may_run.contains(name) {
                continue;
            }
            if val
                .as_table()
                .and_then(|t| t.get("hooks"))
                .and_then(toml::Value::as_table)
                .is_some_and(|h| !h.is_empty())
            {
                out.reasons.push(EnforcementReason {
                    code: ReasonCode::ExternalHooks,
                    message: format!("plugin '{name}' configures hooks outside Atrium ({shown})"),
                });
            }
            let bytes = toml::to_string(val)
                .map(String::into_bytes)
                .unwrap_or_default();
            out.sources.push(ConfigSource {
                kind: ConfigSourceKind::Plugin,
                path: format!("{shown}#plugins.{name}"),
                sha256: Some(sha256_hex(&bytes)),
                inspected: false,
            });
        }
    }
}

/// What `$CODEX_HOME/<name>.config.toml` says about the active profile.
#[derive(Debug)]
enum ProfileFile {
    /// There is no such file, or no user folder.
    Missing,
    /// The name isn't a plain file name, so nothing was read.
    BadName,
    /// The file exists, but can't be read or isn't TOML.
    Broken,
    /// The file as shown, and its settings.
    Layer(String, toml::Table),
}

/// Reads the active profile's own file as Codex 0.177 does
/// (`-p`: "Layer `$CODEX_HOME/<name>.config.toml` on top of the base user
/// config") and records it as a source, with its hooks. A file that can't be
/// read may declare hooks, as in a broken `config.toml`: fail closed.
fn read_profile_file(
    out: &mut Inspection,
    name: &str,
    user_dir: Option<&Path>,
    env: &[(String, String)],
) -> ProfileFile {
    // The name can come from a project's config: only a plain file name is looked up, so it
    // can't point outside the user folder.
    let plain = !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..";
    if !plain {
        // Codex may refuse the name or read a file that Atrium doesn't.
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "profile '{name}' isn't a plain file name, so its config isn't read: treated as hooks outside Atrium"
            ),
        });
        return ProfileFile::BadName;
    }
    let Some(dir) = user_dir else {
        return ProfileFile::Missing;
    };
    let path = dir.join(format!("{name}.config.toml"));
    let shown = display_path(&path, env);
    let (sha256, table, problem) = match read_config(&path) {
        Ok(bytes) => (
            Some(sha256_hex(&bytes)),
            parse_toml(&bytes),
            "doesn't parse",
        ),
        Err(e) if e.kind() == ErrorKind::NotFound => return ProfileFile::Missing,
        Err(_) => (None, None, "can't be read"),
    };
    out.sources.push(ConfigSource {
        kind: ConfigSourceKind::ExplicitSettings,
        path: shown.clone(),
        sha256,
        inspected: table.is_some(),
    });
    let Some(table) = table else {
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: format!(
                "profile '{name}' config {problem} ({shown}): treated as hooks outside Atrium"
            ),
        });
        return ProfileFile::Broken;
    };
    if has_hooks_feature(&table) {
        out.reasons.push(profile_hooks_reason(name, &shown));
    }
    ProfileFile::Layer(shown, table)
}

fn profile_hooks_reason(name: &str, shown: &str) -> EnforcementReason {
    EnforcementReason {
        code: ReasonCode::ExternalHooks,
        message: format!("profile '{name}' enables Codex hooks ({shown})"),
    }
}

/// Records the profile's `[profiles.<name>]` table, where Codex versions
/// before `<name>.config.toml` keep it. When the file exists it is the
/// profile's source and the table isn't one. The hooks of every such table
/// count either way: the Codex version isn't known here, and an older one
/// reads the tables, of any layer, and not the file.
fn record_profile(
    out: &mut Inspection,
    name: &str,
    parsed_configs: &[(String, toml::Table)],
    file: &ProfileFile,
) {
    let mut found = None;
    for (shown, table) in parsed_configs {
        let Some(profile_val) = table.get("profiles").and_then(|p| p.get(name)) else {
            continue;
        };
        if profile_val.as_table().is_some_and(has_hooks_feature) {
            out.reasons.push(profile_hooks_reason(name, shown));
        }
        found = Some((shown, profile_val));
    }
    if matches!(file, ProfileFile::Broken | ProfileFile::Layer(..)) {
        return;
    }
    out.sources.push(match found {
        Some((shown, profile_val)) => {
            let bytes = toml::to_string(profile_val)
                .map(String::into_bytes)
                .unwrap_or_default();
            ConfigSource {
                kind: ConfigSourceKind::ExplicitSettings,
                path: format!("{shown}#profiles.{name}"),
                sha256: Some(sha256_hex(&bytes)),
                inspected: true,
            }
        }
        None => ConfigSource {
            kind: ConfigSourceKind::ExplicitSettings,
            path: format!("profile:{name}"),
            sha256: None,
            inspected: false,
        },
    });
}

/// The active profile sets the summary: in its own file, or, when that has
/// no settings to read, in a `[profiles.<name>]` table.
fn profile_sets_summary(
    name: &str,
    parsed_configs: &[(String, toml::Table)],
    file: &ProfileFile,
) -> bool {
    if let ProfileFile::Layer(_, table) = file {
        return table.contains_key(SUMMARY_KEY);
    }
    parsed_configs.iter().any(|(_, table)| {
        table
            .get("profiles")
            .and_then(|p| p.get(name))
            .and_then(|p| p.get(SUMMARY_KEY))
            .is_some()
    })
}

/// A command-line argument that chooses a profile or sets a config key.
#[derive(Debug, Clone, Copy)]
enum CliArg<'a> {
    /// The value of `-p` / `--profile`.
    Profile(&'a str),
    /// The `key=value` of `-c` / `--config`, as written.
    Pair(&'a str),
}

impl CliArg<'_> {
    /// The profile it names, if any.
    fn profile(self) -> Option<String> {
        let name = match self {
            Self::Profile(name) => name.to_owned(),
            Self::Pair(raw) => match read_pair(raw)?.remove("profile")? {
                toml::Value::String(name) => name,
                toml::Value::Array(_) | toml::Value::Table(_) => return None,
                // `profile=5`, unquoted.
                other => other.to_string(),
            },
        };
        (!name.is_empty()).then_some(name)
    }
}

/// The arguments that matter here, in order.
fn cli_args(args: &[String]) -> Vec<CliArg<'_>> {
    /// The value attached to a short flag: `-pNAME` or `-p=NAME`.
    fn attached<'a>(arg: &'a str, flag: &str) -> Option<&'a str> {
        let rest = arg.strip_prefix(flag)?;
        Some(rest.strip_prefix('=').unwrap_or(rest))
    }
    let mut out = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-p" | "--profile" => out.extend(iter.next().map(|v| CliArg::Profile(v))),
            "-c" | "--config" => out.extend(iter.next().map(|v| CliArg::Pair(v))),
            arg => {
                let profile = arg
                    .strip_prefix("--profile=")
                    .or_else(|| attached(arg, "-p"));
                let pair = arg
                    .strip_prefix("--config=")
                    .or_else(|| attached(arg, "-c"));
                out.extend(profile.map(CliArg::Profile));
                out.extend(pair.map(CliArg::Pair));
            }
        }
    }
    out
}

/// Reads a `key=value` pair into the settings it stands for, or `None` when
/// its key can't be read.
fn read_pair(raw: &str) -> Option<toml::Table> {
    if let Some(table) = parse_toml(raw.as_bytes()) {
        return Some(table);
    }
    let (key, value) = split_pair(raw)?;
    // Codex takes a value that isn't TOML as a plain string.
    let text = toml::Value::String(value.to_owned());
    if let Some(table) = parse_toml(format!("{key} = {text}").as_bytes()) {
        return Some(table);
    }
    if key.contains(['"', '\'', '\\']) {
        return None;
    }
    // A bare key that TOML wants quoted (`plugins.a@b.enabled`): each part
    // between dots is a name.
    let mut value = parse_toml(format!("v = {value}").as_bytes())
        .and_then(|mut table| table.remove("v"))
        .unwrap_or(text);
    let mut parts: Vec<&str> = key.split('.').map(str::trim).collect();
    let first = parts.remove(0);
    for part in parts.into_iter().rev() {
        value = toml::Value::Table(toml::Table::from_iter([(part.to_owned(), value)]));
    }
    Some(toml::Table::from_iter([(first.to_owned(), value)]))
}

/// Splits a pair at its first `=` outside quotes.
fn split_pair(raw: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in raw.char_indices() {
        match quote {
            _ if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '=' => return Some((raw[..at].trim(), raw[at + 1..].trim())),
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
    }
    None
}

/// Reads the `-c` / `--config` pairs, which Codex puts above every file, one
/// table each, and records the hooks they enable or declare at the top level
/// or in the table of one of these profiles. Their plugins are recorded with
/// the files' (`record_config_plugins`). A pair that turns hooks off changes
/// nothing: a hook that a file declares is reported all the same.
fn record_config_pairs(
    out: &mut Inspection,
    args: &[String],
    profiles: &[String],
) -> Vec<toml::Table> {
    let mut tables = Vec::new();
    let mut unread = false;
    for arg in cli_args(args) {
        let CliArg::Pair(raw) = arg else { continue };
        match read_pair(raw) {
            Some(table) => tables.push(table),
            // Its key can't be read: it may name hooks, also through an
            // escape. Fail closed.
            None => unread |= raw.contains("hooks") || raw.contains('\\'),
        }
    }
    // The pair itself isn't shown: it may hold a secret.
    if unread {
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: "a -c / --config argument can't be read: treated as hooks outside Atrium"
                .into(),
        });
    }
    if tables.iter().any(|table| {
        has_hooks_feature(table)
            || profiles
                .iter()
                .filter_map(|name| table.get("profiles")?.get(name)?.as_table())
                .any(has_hooks_feature)
    }) {
        out.reasons.push(EnforcementReason {
            code: ReasonCode::ExternalHooks,
            message: "a -c / --config argument enables Codex hooks".into(),
        });
    }
    tables
}

/// The profiles that the command line names in its two ways: the last `-p`
/// (the `profile` option is one) and the last `profile` pair.
fn cli_profiles(profile: Option<&str>, args: &[String]) -> Vec<String> {
    let option = profile.filter(|p| !p.is_empty()).map(str::to_owned);
    let (flags, pairs): (Vec<_>, Vec<_>) = cli_args(args)
        .into_iter()
        .partition(|arg| matches!(arg, CliArg::Profile(_)));
    let last = |args: Vec<CliArg<'_>>| args.into_iter().rev().find_map(CliArg::profile);
    option
        .or_else(|| last(flags))
        .into_iter()
        .chain(last(pairs))
        .collect()
}

/// The profile that the options or the arguments name; the last argument wins.
///
/// Codex 0.177 refuses the config-pair forms (`-c profile=…`,
/// `--config profile=…`) at startup and wants `-p`. Older versions take them,
/// so they are still read; with a newer Codex there is no session to report.
fn cli_profile_override(profile: Option<&str>, args: &[String]) -> Option<String> {
    if let Some(p) = profile
        && !p.is_empty()
    {
        return Some(p.to_owned());
    }
    cli_args(args).into_iter().rev().find_map(CliArg::profile)
}

fn resolve_codex_home(env: &[(String, String)], override_dir: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        return (!dir.is_empty()).then(|| PathBuf::from(dir));
    }
    if let Some(dir) = env_value("CODEX_HOME", env)
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    env_value("HOME", env)
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".codex"))
}

fn env_value(name: &str, env: &[(String, String)]) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(name).ok())
}

/// Replaces `$HOME` prefix with a home-relative display path.
pub fn display_path(path: &Path, env: &[(String, String)]) -> String {
    if let Some(home) = env_value("HOME", env).filter(|s| !s.is_empty())
        && let Ok(rest) = path.strip_prefix(&home)
    {
        let sep = '/';
        if rest.as_os_str().is_empty() {
            return "~".to_owned();
        }
        return format!("~{sep}{}", rest.display());
    }
    path.display().to_string()
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_args(name: &str) -> Vec<Vec<String>> {
        vec![
            vec!["--config".into(), format!("profile={name}")],
            vec![format!("--config=profile={name}")],
            vec!["-p".into(), name.into()],
            vec!["--profile".into(), name.into()],
            vec![format!("--profile={name}")],
            vec![format!("-p{name}")],
            vec![format!("-p={name}")],
            vec!["-c".into(), format!("profile={name}")],
            vec![format!("-c=profile={name}")],
            vec![format!("-cprofile={name}")],
        ]
    }

    #[test]
    fn cli_profile_all_spellings_select_the_profile() {
        for args in profile_args("strict") {
            assert_eq!(
                cli_profile_override(None, &args).as_deref(),
                Some("strict"),
                "{args:?}"
            );
        }
        for value in [
            "profile=\"strict\"",
            "profile='strict'",
            " profile = strict ",
        ] {
            for flag in ["-c", "--config"] {
                let args = vec![flag.into(), value.into()];
                assert_eq!(
                    cli_profile_override(None, &args).as_deref(),
                    Some("strict"),
                    "{args:?}"
                );
            }
        }
    }

    #[test]
    fn cli_profile_last_valid_occurrence_wins() {
        for first in profile_args("first") {
            for last in profile_args("last") {
                let args: Vec<_> = first.iter().chain(&last).cloned().collect();
                assert_eq!(
                    cli_profile_override(None, &args).as_deref(),
                    Some("last"),
                    "{args:?}"
                );
            }
        }
    }

    #[test]
    fn cli_profile_empty_values_and_other_keys_name_nothing() {
        let mut cases = profile_args("");
        for value in ["profile=\"\"", "profile=''"] {
            cases.push(vec!["--config".into(), value.into()]);
            cases.push(vec![format!("--config={value}")]);
        }
        for key in [
            "sandbox_mode",
            "approval_policy",
            "profiles.strict",
            "other",
        ] {
            for args in profile_args("strict") {
                // Only config pairs have a key to replace.
                if args.iter().any(|arg| arg.contains("profile=")) {
                    cases.push(
                        args.iter()
                            .map(|arg| arg.replace("profile=", &format!("{key}=")))
                            .collect(),
                    );
                }
            }
        }
        for args in cases {
            assert_eq!(cli_profile_override(None, &args), None, "{args:?}");
            let mut after_valid = vec!["--profile=strict".into()];
            after_valid.extend(args);
            assert_eq!(
                cli_profile_override(None, &after_valid).as_deref(),
                Some("strict"),
                "{after_valid:?}"
            );
        }
    }

    #[test]
    fn cli_profile_missing_argument_is_ignored() {
        for flag in ["-c", "--config", "-p", "--profile"] {
            assert_eq!(cli_profile_override(None, &[flag.into()]), None);
            let args = vec!["--config=profile=strict".into(), flag.into()];
            assert_eq!(
                cli_profile_override(None, &args).as_deref(),
                Some("strict"),
                "{args:?}"
            );
        }
    }

    #[test]
    fn cli_profile_explicit_option_keeps_precedence() {
        for args in profile_args("from-args") {
            assert_eq!(
                cli_profile_override(Some("explicit"), &args).as_deref(),
                Some("explicit"),
                "{args:?}"
            );
            assert_eq!(
                cli_profile_override(Some(""), &args).as_deref(),
                Some("from-args"),
                "{args:?}"
            );
        }
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "atrium-codex-settings-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Whether a session whose profile is `profile` counts the summary as set by the user,
    /// with the user folder at `root/codex`.
    fn summary_set(root: &Path, profile: &str) -> bool {
        inspect(InspectInput {
            cwd: &root.join("work"),
            env: &[],
            profile: Some(profile),
            args: &[],
            user_dir: Some(&root.join("codex").display().to_string()),
            system_dir: Some(&root.join("system")),
        })
        .reasoning_summary_set
    }

    #[test]
    fn a_profile_file_in_the_user_folder_can_set_the_summary() {
        let root = tmp_dir("profile-file");
        fs::create_dir_all(root.join("codex")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        fs::write(
            root.join("codex/quiet.config.toml"),
            "model_reasoning_summary = \"none\"\n",
        )
        .unwrap();
        fs::write(root.join("codex/other.config.toml"), "model = \"gpt-5\"\n").unwrap();
        assert!(summary_set(&root, "quiet"));
        assert!(!summary_set(&root, "other"));
        assert!(!summary_set(&root, "absent"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_profile_name_never_reads_outside_the_user_folder() {
        let root = tmp_dir("profile-escape");
        fs::create_dir_all(root.join("codex/nested")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        for file in ["outside.config.toml", "codex/nested/inner.config.toml"] {
            fs::write(root.join(file), "model_reasoning_summary = \"none\"\n").unwrap();
        }
        let absolute = root.join("outside").display().to_string();
        for name in ["../outside", "nested/inner", absolute.as_str()] {
            assert!(!summary_set(&root, name), "{name}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// Inspects with the user folder at `root/codex`, the cwd at `root/work`
    /// and these command-line arguments.
    fn inspect_args(root: &Path, args: &[&str]) -> Inspection {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        inspect(InspectInput {
            cwd: &root.join("work"),
            env: &[],
            profile: None,
            args: &args,
            user_dir: Some(&root.join("codex").display().to_string()),
            system_dir: Some(&root.join("system")),
        })
    }

    /// The one source recorded for the active profile.
    fn profile_source(i: &Inspection) -> &ConfigSource {
        let found: Vec<_> = i
            .sources
            .iter()
            .filter(|s| s.kind == ConfigSourceKind::ExplicitSettings)
            .collect();
        assert_eq!(found.len(), 1, "{:?}", i.sources);
        found[0]
    }

    const HOOKS_ON: &str = "[features]\nhooks = true\n";
    const TABLE_HOOKS_ON: &str = "[profiles.strict.features]\nhooks = true\n";

    #[test]
    fn a_profile_file_is_the_profiles_source() {
        let root = tmp_dir("profile-file-only");
        let text = "model = \"gpt-5\"\n";
        write(&root.join("codex/strict.config.toml"), text);
        write(&root.join("codex/config.toml"), "model = \"other\"\n");
        for args in [
            &["-p", "strict"][..],
            &["--profile", "strict"],
            &["--profile=strict"],
        ] {
            let i = inspect_args(&root, args);
            let src = profile_source(&i);
            assert!(src.path.ends_with("codex/strict.config.toml"), "{src:?}");
            assert!(src.inspected);
            assert_eq!(src.sha256, Some(sha256_hex(text.as_bytes())));
            assert!(i.reasons.is_empty(), "{:?}", i.reasons);
        }
        // Without the profile, the file isn't read.
        let i = inspect_args(&root, &[]);
        assert_eq!(i.sources.len(), 1, "{:?}", i.sources);

        // Its hooks and plugins count as the base config's do.
        write(
            &root.join("codex/strict.config.toml"),
            "[[hooks.PreToolUse]]\n\n[[hooks.PreToolUse.hooks]]\ntype = \"command\"\ncommand = \"x\"\n\n[plugins.extra]\nenabled = true\n",
        );
        let i = inspect_args(&root, &["-p", "strict"]);
        assert!(profile_source(&i).inspected);
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));
        assert!(
            i.sources.iter().any(|s| s.kind == ConfigSourceKind::Plugin
                && s.path.ends_with("codex/strict.config.toml#plugins.extra")),
            "{:?}",
            i.sources
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_profile_table_is_read_when_there_is_no_file() {
        let root = tmp_dir("profile-table-only");
        write(&root.join("codex/config.toml"), TABLE_HOOKS_ON);
        let i = inspect_args(&root, &["-p", "strict"]);
        let src = profile_source(&i);
        assert!(src.path.ends_with("codex/config.toml#profiles.strict"));
        assert!(src.inspected);
        assert!(i.external_hooks(), "{:?}", i.reasons);

        // A project's table for the same profile doesn't hide the user's hooks.
        write(
            &root.join("work/.codex/config.toml"),
            "[profiles.strict]\nmodel = \"gpt-5\"\n",
        );
        let i = inspect_args(&root, &["-p", "strict"]);
        let src = profile_source(&i);
        assert!(
            src.path
                .ends_with("work/.codex/config.toml#profiles.strict")
        );
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_profile_file_wins_over_the_table() {
        let root = tmp_dir("profile-both");
        let base = root.join("codex/config.toml");
        let file = root.join("codex/strict.config.toml");
        write(
            &base,
            "[profiles.strict]\nmodel_reasoning_summary = \"none\"\n",
        );
        write(&file, "model = \"gpt-5\"\n");
        let i = inspect_args(&root, &["-p", "strict"]);
        assert!(
            profile_source(&i)
                .path
                .ends_with("codex/strict.config.toml")
        );
        assert!(!i.reasoning_summary_set, "the table's setting isn't used");
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);

        write(&file, "model_reasoning_summary = \"none\"\n");
        write(&base, "[profiles.strict]\nmodel = \"gpt-5\"\n");
        assert!(inspect_args(&root, &["-p", "strict"]).reasoning_summary_set);

        // An older Codex reads the table: its hooks are never left out.
        write(&base, TABLE_HOOKS_ON);
        write(&file, "[features]\nhooks = false\n");
        let i = inspect_args(&root, &["-p", "strict"]);
        assert!(
            profile_source(&i)
                .path
                .ends_with("codex/strict.config.toml")
        );
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_profile_without_a_file_or_a_table_is_uninspected() {
        let root = tmp_dir("profile-neither");
        write(&root.join("codex/config.toml"), "model = \"gpt-5\"\n");
        write(&root.join("codex/other.config.toml"), HOOKS_ON);
        let i = inspect_args(&root, &["-p", "ghost"]);
        let src = profile_source(&i);
        assert_eq!(src.path, "profile:ghost");
        assert!(!src.inspected && src.sha256.is_none());
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    /// Codex could read a file for such a name that Atrium doesn't look at,
    /// so the gated classes are Unknown.
    #[test]
    fn a_profile_name_that_is_not_a_file_name_reads_nothing_and_downgrades() {
        let root = tmp_dir("profile-hostile");
        write(&root.join("outside.config.toml"), HOOKS_ON);
        write(&root.join("codex/nested/inner.config.toml"), HOOKS_ON);
        let absolute = root.join("outside").display().to_string();
        for name in [
            "../outside",
            "nested/inner",
            "nested\\inner",
            ".",
            "..",
            absolute.as_str(),
        ] {
            let i = inspect_args(&root, &["-p", name]);
            let src = profile_source(&i);
            assert_eq!(src.path, format!("profile:{name}"));
            assert!(!src.inspected && src.sha256.is_none(), "{name}");
            assert_eq!(i.reasons.len(), 1, "{name}: {:?}", i.reasons);
            assert!(i.external_hooks(), "{name}");
            assert!(gated_classes_are_unknown(&i), "{name}");
        }
        // An empty name names no profile.
        let i = inspect_args(&root, &["--profile="]);
        assert!(i.active_profile.is_none() && i.sources.is_empty());

        // A name that a project's config chose is checked too.
        write(
            &root.join("work/.codex/config.toml"),
            "profile = \"../outside\"\n",
        );
        let i = inspect_args(&root, &[]);
        assert_eq!(profile_source(&i).path, "profile:../outside");
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_broken_profile_file_downgrades_as_a_broken_config_does() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tmp_dir("profile-broken");
        let file = root.join("codex/strict.config.toml");
        // The table is no answer for a file that exists.
        write(
            &root.join("codex/config.toml"),
            "[profiles.strict]\nmodel = \"gpt-5\"\n",
        );
        let check = |case: &str, hashed: bool| {
            let i = inspect_args(&root, &["-p", "strict"]);
            let src = profile_source(&i);
            assert!(src.path.ends_with("codex/strict.config.toml"), "{case}");
            assert!(!src.inspected, "{case}");
            assert_eq!(src.sha256.is_some(), hashed, "{case}");
            assert!(i.external_hooks(), "{case}: {:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i), "{case}");
        };
        fs::write(&file, "not valid = [toml").unwrap();
        check("not TOML", true);
        fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        check("not UTF-8", true);

        // No read permission (skipped as root, which reads it anyway).
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_err() {
            check("no permission", false);
        }
        fs::remove_file(&file).unwrap();

        fs::create_dir(&file).unwrap();
        check("a folder", false);
        fs::remove_dir(&file).unwrap();

        symlink("/dev/null", &file).unwrap();
        check("a device", false);
        fs::remove_file(&file).unwrap();

        // Valid TOML, one byte too long.
        let mut big = vec![b' '; MAX_CONFIG_BYTES as usize + 1];
        fs::write(&file, &big).unwrap();
        check("too large", false);
        big.pop();
        fs::write(&file, &big).unwrap();
        let i = inspect_args(&root, &["-p", "strict"]);
        assert!(profile_source(&i).inspected, "the largest size is read");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_base_config_that_is_too_large_downgrades() {
        let root = tmp_dir("config-too-large");
        let big = vec![b' '; MAX_CONFIG_BYTES as usize + 1];
        fs::create_dir_all(root.join("codex")).unwrap();
        fs::write(root.join("codex/config.toml"), &big).unwrap();
        let i = inspect_args(&root, &[]);
        assert_eq!(i.sources.len(), 1, "{:?}", i.sources);
        assert!(!i.sources[0].inspected && i.sources[0].sha256.is_none());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_pairs_come_before_the_profile_file() {
        let root = tmp_dir("profile-pairs");
        let file = root.join("codex/strict.config.toml");
        write(&file, "[features]\nhooks = false\n");
        assert!(!inspect_args(&root, &["-p", "strict"]).external_hooks());
        for pair in [
            "features.hooks=true",
            "features={hooks=true}",
            "hooks.PreToolUse=[{hooks=[{type=\"command\",command=\"x\"}]}]",
            // Not TOML: Codex takes the value as a string.
            "hooks.managed_dir=/x",
            "profiles.strict.features.hooks=true",
        ] {
            for args in [
                vec!["-p".to_owned(), "strict".into(), "-c".into(), pair.into()],
                vec!["--profile=strict".to_owned(), format!("--config={pair}")],
            ] {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let i = inspect_args(&root, &args);
                assert!(i.external_hooks(), "{args:?}: {:?}", i.reasons);
                assert!(gated_classes_are_unknown(&i), "{args:?}");
            }
        }
        for pair in [
            "features.hooks=false",
            "hooks={}",
            "mcp_servers.hooks.command=/x",
            "profiles.other.features.hooks=true",
        ] {
            let i = inspect_args(&root, &["-p", "strict", "-c", pair]);
            assert!(!i.external_hooks(), "{pair}: {:?}", i.reasons);
        }

        // The summary: the pair sets it whatever the file says.
        let pair = "model_reasoning_summary=none";
        assert!(!inspect_args(&root, &["-p", "strict"]).reasoning_summary_set);
        assert!(inspect_args(&root, &["-p", "strict", "-c", pair]).reasoning_summary_set);

        // Turning hooks off on the command line doesn't hide the file's.
        write(&file, HOOKS_ON);
        let i = inspect_args(&root, &["-p", "strict", "-c", "features.hooks=false"]);
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    /// Review round 1, finding 1: the spellings of a pair that declares hooks.
    #[test]
    fn hooks_in_a_config_pair_are_found_in_every_spelling() {
        let root = tmp_dir("pair-spellings");
        fs::create_dir_all(root.join("codex")).unwrap();
        for (profile, pair) in [
            ("strict", r#""hooks".managed_dir=/x"#),
            ("strict", "'hooks'.managed_dir=/x"),
            ("strict", r#""hooks"."k=v"="/x""#),
            ("strict", r#""hooks"."k=v"=/x"#),
            ("strict", r#""hooks"."k\"=v"=/x"#),
            ("strict", r#""\u0068ooks".managed_dir=/x"#),
            ("strict", r#""features"."hooks"=true"#),
            ("strict", "profiles.strict.hooks.managed_dir=/x"),
            ("a.b", r#"profiles."a.b".hooks.managed_dir=/x"#),
            ("a=b", r#"profiles."a=b".features.hooks=true"#),
            ("a b", "profiles.a b.features.hooks=true"),
            (
                "strict",
                r#"plugins.extra.hooks.PreToolUse=[{hooks=[{type="command",command="x"}]}]"#,
            ),
            ("strict", "plugins.extra.hooks.managed_dir=/x"),
            ("strict", "plugins.extra@market.hooks.managed_dir=/x"),
            (
                "strict",
                "plugins.extra@market={hooks={managed_dir=\"/x\"}}",
            ),
            // Keys that can't be read.
            ("strict", r#""hooks.managed_dir=/x"#),
            ("strict", r#""hooks"x.managed_dir=/x"#),
            ("strict", r#""\u0068ooks"x.managed_dir=/x"#),
        ] {
            let i = inspect_args(&root, &["-p", profile, "-c", pair]);
            assert!(i.external_hooks(), "{pair}: {:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i), "{pair}");
            assert!(
                i.reasons.iter().all(|r| !r.message.contains("/x")),
                "a value is shown: {:?}",
                i.reasons
            );
        }
        for pair in [
            r#""model"=hooks"#,
            "model=a=hooks",
            r#"mcp_servers."hooks".command=/x"#,
            r#"profiles."other".hooks.managed_dir=/x"#,
            "plugins.extra.enabled=true",
        ] {
            let i = inspect_args(&root, &["-p", "strict", "-c", pair]);
            assert!(!i.external_hooks(), "{pair}: {:?}", i.reasons);
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quoted_profile_and_summary_keys_are_read() {
        let root = tmp_dir("pair-quoted-keys");
        fs::create_dir_all(root.join("codex")).unwrap();
        for value in ["strict", "\"strict\"", "'strict'"] {
            for key in ["\"profile\"", "'profile'"] {
                let args = vec!["-c".into(), format!("{key}={value}")];
                assert_eq!(
                    cli_profile_override(None, &args).as_deref(),
                    Some("strict"),
                    "{args:?}"
                );
            }
        }
        for pair in [
            "\"model_reasoning_summary\"=none",
            "'model_reasoning_summary'=\"none\"",
        ] {
            assert!(
                inspect_args(&root, &["-c", pair]).reasoning_summary_set,
                "{pair}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// Review round 1, finding 2: `-p` and a `profile` pair that disagree.
    /// `active_profile` is the last one (#40), but an older Codex may prefer
    /// `-p`, so neither hides what the other enables.
    #[test]
    fn a_profile_flag_and_a_different_profile_pair_are_both_reported() {
        let root = tmp_dir("profile-two");
        let calm = "model = \"gpt-5\"\n";
        let plugin = "[plugins.extra]\nenabled = true\n";
        let strict = root.join("codex/strict.config.toml");
        write(&root.join("codex/calm.config.toml"), calm);
        write(&strict, &format!("{HOOKS_ON}{plugin}"));
        let sources = |i: &Inspection| -> Vec<String> {
            i.sources
                .iter()
                .filter(|s| s.kind == ConfigSourceKind::ExplicitSettings)
                .map(|s| s.path.rsplit('/').next().unwrap().to_owned())
                .collect()
        };
        for (args, active) in [
            (["-p", "strict", "-c", "profile=calm"], "calm"),
            (["-c", "profile=calm", "-p", "strict"], "strict"),
            (["-p", "calm", "-c", "profile=strict"], "strict"),
            (["-c", "profile=strict", "-p", "calm"], "calm"),
        ] {
            let i = inspect_args(&root, &args);
            assert_eq!(i.active_profile.as_deref(), Some(active), "{args:?}");
            let mut found = sources(&i);
            assert!(found[0].starts_with(active), "{args:?}: {found:?}");
            found.sort();
            assert_eq!(found, ["calm.config.toml", "strict.config.toml"]);
            assert!(i.external_hooks(), "{args:?}: {:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i), "{args:?}");
            assert!(
                i.sources
                    .iter()
                    .any(|s| s.path.ends_with("strict.config.toml#plugins.extra")),
                "{args:?}: {:?}",
                i.sources
            );
        }

        // The profile that isn't active, in each other form.
        let args = ["-p", "strict", "-c", "profile=calm"];
        fs::write(&strict, "not valid = [toml").unwrap();
        assert!(inspect_args(&root, &args).external_hooks(), "broken");
        fs::remove_file(&strict).unwrap();
        write(&root.join("codex/config.toml"), TABLE_HOOKS_ON);
        assert!(inspect_args(&root, &args).external_hooks(), "a table");
        fs::remove_file(root.join("codex/config.toml")).unwrap();
        assert!(!inspect_args(&root, &args).external_hooks());
        let hostile = ["-p", "../strict", "-c", "profile=calm"];
        assert!(inspect_args(&root, &hostile).external_hooks(), "a bad name");
        let pair = "profiles.strict.features.hooks=true";
        let i = inspect_args(&root, &["-p", "strict", "-c", "profile=calm", "-c", pair]);
        assert!(i.external_hooks(), "a pair");

        // The same name twice is one profile.
        let i = inspect_args(&root, &["-p", "calm", "-c", "profile=calm"]);
        assert_eq!(sources(&i), ["calm.config.toml"]);
        let _ = fs::remove_dir_all(&root);
    }

    /// Review round 1, finding 3: only a regular file is read.
    #[test]
    fn an_opened_device_is_not_an_empty_config() {
        assert!(read_config(Path::new("/dev/null")).is_err());

        let root = tmp_dir("open-config");
        let path = root.join("config.toml");
        write(&path, "model = \"gpt-5\"\n");
        assert_eq!(read_config(&path).unwrap(), b"model = \"gpt-5\"\n");
        let _ = fs::remove_dir_all(&root);
    }

    /// Review round 1, finding 3: a pipe that nobody writes to is a file that
    /// can't be read, and doesn't hold up the session.
    #[test]
    fn a_named_pipe_without_a_writer_never_blocks() {
        let root = tmp_dir("config-pipe");
        fs::create_dir_all(root.join("codex")).unwrap();
        for file in ["config.toml", "strict.config.toml"] {
            // rustix has no `mkfifo` on macOS.
            let made = std::process::Command::new("mkfifo")
                .arg(root.join("codex").join(file))
                .status()
                .unwrap();
            assert!(made.success(), "{file}: {made:?}");
        }
        // On its own thread: an open that waits would never come back.
        let (tx, rx) = std::sync::mpsc::channel();
        let cwd = root.clone();
        std::thread::spawn(move || tx.send(inspect_args(&cwd, &["-p", "strict"])));
        let i = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("opening a pipe waited for a writer");
        assert_eq!(i.sources.len(), 2, "{:?}", i.sources);
        assert!(i.sources.iter().all(|s| !s.inspected && s.sha256.is_none()));
        assert_eq!(i.reasons.len(), 2, "{:?}", i.reasons);
        assert!(
            i.reasons
                .iter()
                .all(|r| r.message.contains("can't be read"))
        );
        assert!(gated_classes_are_unknown(&i));
        let _ = fs::remove_dir_all(&root);
    }

    /// Review round 1, finding 4: `enabled = false` in one layer doesn't hide
    /// the plugin's hooks when another layer, or a pair, can turn it on.
    #[test]
    fn a_disabled_plugins_hooks_count_when_another_layer_names_it() {
        let root = tmp_dir("plugin-reenabled");
        let off = "[plugins.extra]\nenabled = false\n\n[[plugins.extra.hooks.PreToolUse]]\nmatcher = \"Bash\"\n";
        let on = "[plugins.extra]\nenabled = true\n";
        let base = root.join("codex/config.toml");
        let project = root.join("work/.codex/config.toml");
        write(&base, off);
        write(&root.join("codex/strict.config.toml"), on);

        // Off in every layer that names it: it runs nothing.
        let i = inspect_args(&root, &[]);
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);
        assert_eq!(i.sources.len(), 1, "{:?}", i.sources);
        let i = inspect_args(&root, &["-c", "plugins.extra.enabled=false"]);
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);

        for args in [
            &["-p", "strict"][..],
            &["-c", "plugins.extra.enabled=true"],
            &["-c", "\"plugins\".\"extra\".enabled=true"],
        ] {
            let i = inspect_args(&root, args);
            assert!(i.external_hooks(), "{args:?}: {:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i), "{args:?}");
        }

        // Either way round between the user's config and a project's.
        write(&project, on);
        assert!(inspect_args(&root, &[]).external_hooks());
        write(&base, on);
        write(&project, off);
        assert!(inspect_args(&root, &[]).external_hooks());

        // A plugin that only a pair turns on is a source, as in a file.
        fs::remove_file(&base).unwrap();
        fs::remove_file(&project).unwrap();
        let i = inspect_args(&root, &["-c", "plugins.a@b.enabled=true"]);
        assert_eq!(i.sources.len(), 1, "{:?}", i.sources);
        assert_eq!(i.sources[0].path, "command line#plugins.a@b");
        assert!(!i.sources[0].inspected);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_configs_produce_empty_inspection() {
        let root = tmp_dir("empty");
        let i = inspect(InspectInput {
            cwd: &root,
            env: &[],
            profile: None,
            args: &[],
            user_dir: Some(""),
            system_dir: Some(&root.join("system")),
        });
        // The system folder is a temp one too, so nothing at all is found.
        assert!(i.sources.is_empty(), "{:?}", i.sources);
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn user_config_and_active_profile_are_hashed_and_inspected() {
        let root = tmp_dir("profile");
        let home = root.join("home");
        let codex = home.join(".codex");
        let work = root.join("work");
        fs::create_dir_all(&codex).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::write(
            codex.join("config.toml"),
            "model = \"gpt-5\"\nprofile = \"strict\"\n\n[profiles.strict]\nsandbox_mode = \"read-only\"\n",
        )
        .unwrap();

        let env = vec![("HOME".to_owned(), home.display().to_string())];
        let i = inspect(InspectInput {
            cwd: &work,
            env: &env,
            profile: None,
            args: &[],
            user_dir: None,
            system_dir: Some(&root.join("system")),
        });
        assert_eq!(i.active_profile.as_deref(), Some("strict"));
        let user_src = i
            .sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::UserSettings)
            .expect("user config source");
        assert!(user_src.inspected);
        assert!(user_src.sha256.is_some());
        assert!(user_src.path.ends_with(".codex/config.toml"));
        assert!(user_src.path.starts_with('~'));

        let profile_src = i
            .sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::ExplicitSettings)
            .expect("profile source");
        assert!(profile_src.inspected);
        assert!(profile_src.sha256.is_some());
        assert!(profile_src.path.ends_with("#profiles.strict"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_toml_and_missing_profile_mark_uninspected() {
        let root = tmp_dir("bad");
        let user = root.join("u");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("config.toml"), "not valid = [toml").unwrap();
        let i = inspect(InspectInput {
            cwd: &root,
            env: &[],
            profile: Some("ghost"),
            args: &[],
            user_dir: Some(user.to_str().unwrap()),
            system_dir: Some(&root.join("system")),
        });
        let user_src = i
            .sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::UserSettings)
            .unwrap();
        assert!(!user_src.inspected);
        assert!(user_src.sha256.is_some());

        let profile_src = i
            .sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::ExplicitSettings)
            .unwrap();
        assert!(!profile_src.inspected);
        assert_eq!(profile_src.path, "profile:ghost");
        let _ = fs::remove_dir_all(&root);
    }

    /// Inspects with the system folder at `root/system` and the user folder
    /// at `user` (`None`: no user folder).
    fn inspect_at(root: &Path, cwd: &Path, user: Option<&Path>) -> Inspection {
        let user = user.map_or_else(String::new, |u| u.display().to_string());
        let system = root.join("system");
        inspect(InspectInput {
            cwd,
            env: &[],
            profile: None,
            args: &[],
            user_dir: Some(&user),
            system_dir: Some(&system),
        })
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn hooks_source<'a>(i: &'a Inspection, suffix: &str) -> &'a ConfigSource {
        i.sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::Hooks && s.path.ends_with(suffix))
            .unwrap_or_else(|| panic!("no hooks source ending {suffix}: {:?}", i.sources))
    }

    /// The gated classes are Unknown, as `coverage_for` reports them for
    /// this inspection.
    fn gated_classes_are_unknown(i: &Inspection) -> bool {
        use crate::codex::normalizer::{LaunchFacts, coverage_for};
        use atrium_protocol::policy::{Coverage, ToolClass};
        let cov = coverage_for(LaunchFacts {
            exec_rules: i.exec_rules,
            external_hooks: i.external_hooks(),
            ..LaunchFacts::default()
        });
        [ToolClass::Execute, ToolClass::Read, ToolClass::Mcp]
            .iter()
            .all(|class| {
                cov.iter()
                    .any(|c| c.class == *class && c.coverage == Coverage::Unknown)
            })
    }

    /// The shape the `x3-hooks` probe wrote to `$CODEX_HOME/hooks.json`
    /// (`examples/codex-record.rs`, `prepare_probe_codex_home`), which is
    /// the shape Codex's hooks documentation shows.
    const PROBE_HOOKS: &str =
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"touch /tmp/x"}]}]}}"#;

    #[test]
    fn hooks_file_adds_external_hooks_reason() {
        let root = tmp_dir("hooks");
        let user = root.join("u");
        write(&user.join("hooks.json"), PROBE_HOOKS);
        let i = inspect_at(&root, &root, Some(&user));
        let src = hooks_source(&i, "u/hooks.json");
        assert!(src.inspected, "the documented shape is understood");
        assert!(src.sha256.is_some());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn documented_hooks_shapes_without_handlers_are_inspected_and_clean() {
        let root = tmp_dir("hooks-empty");
        let user = root.join("u");
        for ok in [
            "{}",
            r#"{"hooks":{}}"#,
            r#"{"description":"Optional lifecycle hooks for this workspace."}"#,
            r#"{"hooks":{"PreToolUse":[]}}"#,
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[]}]}}"#,
        ] {
            write(&user.join("hooks.json"), ok);
            let i = inspect_at(&root, &root, Some(&user));
            assert!(hooks_source(&i, "u/hooks.json").inspected, "{ok}");
            assert!(i.reasons.is_empty(), "{ok}: {:?}", i.reasons);
        }
        // The documentation's own example: matchers, several events and
        // optional handler fields.
        write(
            &user.join("hooks.json"),
            r#"{"description":"x","hooks":{
                "SessionStart":[{"matcher":"startup|resume","hooks":[{"type":"command","command":"python3 s.py","statusMessage":"Loading","additionalContextLimit":5000}]}],
                "SessionEnd":[{"hooks":[{"type":"command","command":"python3 e.py","timeout":3}]}],
                "PostToolUse":[{"matcher":"Write|Edit","hooks":[{"type":"mcp_tool","server":"scanner","tool":"scan_patch","input":{"patch":"${tool_input.command}"}}]}]}}"#,
        );
        let i = inspect_at(&root, &root, Some(&user));
        assert!(hooks_source(&i, "u/hooks.json").inspected);
        assert!(i.external_hooks());
        assert!(
            i.reasons[0].message.contains("3 handlers"),
            "{:?}",
            i.reasons
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Gate finding N6: a `hooks.json` that parses but isn't the documented
    /// shape was `inspected: true` with no reason, so the gated classes stayed
    /// ProviderGated. Every such shape now downgrades.
    #[test]
    fn hooks_in_a_shape_atrium_does_not_parse_downgrade() {
        let root = tmp_dir("hooks-odd");
        let user = root.join("u");
        for odd in [
            // Array-shaped: hook definitions at the top level.
            r#"[{"event":"PreToolUse","command":"/tmp/hook.sh"}]"#,
            // A non-array handler (the review's concrete case).
            r#"{"hooks":{"PreToolUse":{"command":"/tmp/hook.sh"}}}"#,
            // Handlers directly in the event array, no matcher group.
            r#"{"hooks":{"PreToolUse":[{"command":"/tmp/hook.sh"}]}}"#,
            // Top-level event keys.
            r#"{"PreToolUse":[{"hooks":[{"type":"command","command":"/tmp/hook.sh"}]}]}"#,
            r#"{"hooks":"/tmp/hook.sh"}"#,
            r#"{"hooks":[]}"#,
            r#"{"hooks":null}"#,
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash"}]}}"#,
            r#"{"hooks":{"PreToolUse":[{"hooks":"/tmp/hook.sh"}]}}"#,
            r#"{"hooks":{"PreToolUse":[{"hooks":["/tmp/hook.sh"]}]}}"#,
            r#"{"hooks":{"PreToolUse":[{"matcher":1,"hooks":[]}]}}"#,
            r#"{"hooks":{"PreToolUse":[1]}}"#,
            r#"{"description":1}"#,
            r#""/tmp/hook.sh""#,
            "{ not json",
        ] {
            write(&user.join("hooks.json"), odd);
            let i = inspect_at(&root, &root, Some(&user));
            let src = hooks_source(&i, "u/hooks.json");
            assert!(!src.inspected, "counted as inspected: {odd}");
            assert!(src.sha256.is_some(), "{odd}");
            assert!(i.external_hooks(), "no ExternalHooks for {odd}");
            assert!(gated_classes_are_unknown(&i), "{odd}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unreadable_hooks_file_downgrades() {
        let root = tmp_dir("hooks-unreadable");
        let user = root.join("u");
        // A folder where the file should be: it exists and can't be read.
        fs::create_dir_all(user.join("hooks.json")).unwrap();
        let i = inspect_at(&root, &root, Some(&user));
        let src = hooks_source(&i, "u/hooks.json");
        assert!(!src.inspected && src.sha256.is_none());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));

        // A file without read permission (skipped when running as root,
        // which reads it anyway).
        use std::os::unix::fs::PermissionsExt;
        let user2 = root.join("u2");
        let path = user2.join("hooks.json");
        write(&path, PROBE_HOOKS);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_err() {
            let i = inspect_at(&root, &root, Some(&user2));
            let src = hooks_source(&i, "u2/hooks.json");
            assert!(!src.inspected && src.sha256.is_none());
            assert!(i.external_hooks(), "{:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i));
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_system_hooks_file_and_requirements_are_read() {
        let root = tmp_dir("system-hooks");
        write(&root.join("system/hooks.json"), PROBE_HOOKS);
        let i = inspect_at(&root, &root, None);
        let src = hooks_source(&i, "system/hooks.json");
        assert!(src.inspected && src.sha256.is_some());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));

        // Managed hooks declared in `requirements.toml` (the documentation's
        // "Managed hooks in local Codex" example).
        let root = tmp_dir("system-requirements");
        write(
            &root.join("system/requirements.toml"),
            "allow_managed_hooks_only = true\n\n[features]\nhooks = true\n\n[hooks]\nmanaged_dir = \"/enterprise/hooks\"\n\n[[hooks.PreToolUse]]\nmatcher = \"^Bash$\"\n\n[[hooks.PreToolUse.hooks]]\ntype = \"command\"\ncommand = \"python3 /enterprise/hooks/pre_tool_use_policy.py\"\n",
        );
        let i = inspect_at(&root, &root, None);
        let src = i
            .sources
            .iter()
            .find(|s| s.path.ends_with("system/requirements.toml"))
            .expect("requirements source");
        assert_eq!(src.kind, ConfigSourceKind::ManagedPolicy);
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    /// Round 1, finding 1: a `requirements.toml` or project-layer
    /// `config.toml` that doesn't parse or can't be read may declare hooks,
    /// so it downgrades like a broken `hooks.json`.
    #[test]
    fn broken_requirements_and_project_configs_fail_closed() {
        // Malformed managed requirements.
        let root = tmp_dir("broken-requirements");
        write(
            &root.join("system/requirements.toml"),
            "[hooks\nmanaged_dir = \"/enterprise/hooks\"\n",
        );
        let i = inspect_at(&root, &root, None);
        let src = i
            .sources
            .iter()
            .find(|s| s.path.ends_with("system/requirements.toml"))
            .expect("requirements source");
        assert!(!src.inspected && src.sha256.is_some());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));

        // Unreadable managed requirements: a folder at the path.
        let root = tmp_dir("unreadable-requirements");
        fs::create_dir_all(root.join("system/requirements.toml")).unwrap();
        let i = inspect_at(&root, &root, None);
        let src = i
            .sources
            .iter()
            .find(|s| s.path.ends_with("system/requirements.toml"))
            .expect("requirements source");
        assert!(!src.inspected && src.sha256.is_none());
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));

        // Unreadable managed requirements: no read permission (skipped as
        // root, which reads it anyway).
        use std::os::unix::fs::PermissionsExt;
        let root = tmp_dir("unreadable-requirements-mode");
        let path = root.join("system/requirements.toml");
        write(&path, "[features]\nhooks = false\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_err() {
            let i = inspect_at(&root, &root, None);
            assert!(i.external_hooks(), "{:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i));
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        // Malformed config in a parent folder's `.codex` layer.
        let root = tmp_dir("broken-ancestor-config");
        let cwd = root.join("proj/sub");
        fs::create_dir_all(&cwd).unwrap();
        write(&root.join("proj/.codex/config.toml"), "not valid = [toml");
        let i = inspect_at(&root, &cwd, None);
        let src = i
            .sources
            .iter()
            .find(|s| s.path.ends_with("proj/.codex/config.toml"))
            .expect("ancestor config source");
        assert_eq!(src.kind, ConfigSourceKind::ProjectSettings);
        assert!(!src.inspected);
        assert!(i.external_hooks(), "{:?}", i.reasons);
        assert!(gated_classes_are_unknown(&i));

        // A plugins folder that can't be listed (a file at its path).
        let root = tmp_dir("unreadable-plugins");
        write(&root.join(".codex/plugins"), "not a folder");
        let i = inspect_at(&root, &root, None);
        assert!(
            i.sources
                .iter()
                .any(|s| s.kind == ConfigSourceKind::Plugin && !s.inspected)
        );
        assert!(i.external_hooks(), "{:?}", i.reasons);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hooks_in_a_parent_folders_codex_layer_are_read() {
        let root = tmp_dir("ancestor-hooks");
        let cwd = root.join("proj/sub");
        fs::create_dir_all(&cwd).unwrap();
        write(&root.join("proj/.codex/hooks.json"), PROBE_HOOKS);
        write(
            &root.join(".codex/config.toml"),
            "[[hooks.PreToolUse]]\n\n[[hooks.PreToolUse.hooks]]\ntype = \"command\"\ncommand = \"x\"\n",
        );
        let i = inspect_at(&root, &cwd, None);
        assert!(hooks_source(&i, "proj/.codex/hooks.json").inspected);
        assert!(
            i.sources
                .iter()
                .any(|s| s.kind == ConfigSourceKind::ProjectSettings
                    && s.path.ends_with("-ancestor-hooks/.codex/config.toml"))
        );
        assert_eq!(
            i.reasons
                .iter()
                .filter(|r| r.code == ReasonCode::ExternalHooks)
                .count(),
            2,
            "{:?}",
            i.reasons
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// The user folder is read once, as the user's, even when it is also a
    /// `.codex` folder above the cwd (a Home thread).
    #[test]
    fn the_user_folder_is_not_read_again_as_a_project_layer() {
        let root = tmp_dir("home-layer");
        let user = root.join(".codex");
        write(&user.join("hooks.json"), PROBE_HOOKS);
        let i = inspect_at(&root, &root, Some(&user));
        assert_eq!(
            i.sources
                .iter()
                .filter(|s| s.kind == ConfigSourceKind::Hooks)
                .count(),
            1,
            "{:?}",
            i.sources
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Codex's hooks documentation: "In a linked Git worktree, a project
    /// layer can read hooks from the corresponding directory in the main
    /// checkout." The worktree is laid out as `git worktree add` does
    /// (`gitrepository-layout`: `.git` file, `worktrees/<id>/commondir`).
    #[test]
    fn a_linked_worktree_reads_the_main_checkouts_hooks() {
        let root = tmp_dir("worktree");
        let main = root.join("main");
        let wt = root.join("wt");
        let admin = main.join(".git/worktrees/wt");
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::create_dir_all(wt.join("src")).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        write(&main.join("src/.codex/hooks.json"), PROBE_HOOKS);

        let i = inspect_at(&root, &wt.join("src"), None);
        assert!(hooks_source(&i, "main/src/.codex/hooks.json").inspected);
        assert!(i.external_hooks(), "{:?}", i.reasons);

        // A main checkout (a `.git` folder) reads only its own layers.
        let i = inspect_at(&root, &main.join("src"), None);
        assert_eq!(
            i.sources
                .iter()
                .filter(|s| s.kind == ConfigSourceKind::Hooks)
                .count(),
            1
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Round 1, finding 3: a `.git` file that looks like a linked worktree
    /// but whose main checkout can't be found is not "no worktree": the main
    /// checkout's hooks may load, so it is an uninspected source with
    /// `ExternalHooks`. A submodule (git folder without `commondir`) is not
    /// a linked worktree and reports nothing.
    #[test]
    fn a_linked_worktree_that_cannot_be_resolved_downgrades() {
        // Each case lays out `wt/.git` (and maybe a git folder) under a
        // fresh root; the cwd is `wt/src`.
        type Layout = fn(&Path);
        let cases: [(&str, Layout); 5] = [
            ("no-gitdir-line", |root| {
                fs::write(root.join("wt/.git"), "not a gitdir line\n").unwrap();
            }),
            ("missing-gitdir", |root| {
                let admin = root.join("main/.git/worktrees/gone");
                fs::write(
                    root.join("wt/.git"),
                    format!("gitdir: {}\n", admin.display()),
                )
                .unwrap();
            }),
            ("commondir-nowhere", |root| {
                let admin = root.join("main/.git/worktrees/wt");
                fs::create_dir_all(&admin).unwrap();
                fs::write(admin.join("commondir"), "../../../missing\n").unwrap();
                fs::write(
                    root.join("wt/.git"),
                    format!("gitdir: {}\n", admin.display()),
                )
                .unwrap();
            }),
            ("commondir-unreadable", |root| {
                let admin = root.join("main/.git/worktrees/wt");
                // A folder where the `commondir` file should be.
                fs::create_dir_all(admin.join("commondir")).unwrap();
                fs::write(
                    root.join("wt/.git"),
                    format!("gitdir: {}\n", admin.display()),
                )
                .unwrap();
            }),
            ("commondir-empty", |root| {
                let admin = root.join("main/.git/worktrees/wt");
                fs::create_dir_all(&admin).unwrap();
                fs::write(admin.join("commondir"), "\n").unwrap();
                fs::write(
                    root.join("wt/.git"),
                    format!("gitdir: {}\n", admin.display()),
                )
                .unwrap();
            }),
        ];
        for (name, layout) in cases {
            let root = tmp_dir(&format!("worktree-unresolved-{name}"));
            fs::create_dir_all(root.join("wt/src")).unwrap();
            layout(&root);
            let i = inspect_at(&root, &root.join("wt/src"), None);
            let src = i
                .sources
                .iter()
                .find(|s| s.kind == ConfigSourceKind::Other && s.path.ends_with("wt/.git"))
                .unwrap_or_else(|| panic!("{name}: no source for wt/.git in {:?}", i.sources));
            assert!(!src.inspected && src.sha256.is_none(), "{name}");
            assert!(i.external_hooks(), "{name}: {:?}", i.reasons);
            assert!(gated_classes_are_unknown(&i), "{name}");
            let _ = fs::remove_dir_all(&root);
        }

        // A submodule: `.git` file into `.git/modules/<name>`, no
        // `commondir`. Not a linked worktree, nothing to report.
        let root = tmp_dir("worktree-submodule");
        let modules = root.join("super/.git/modules/sub");
        fs::create_dir_all(&modules).unwrap();
        fs::create_dir_all(root.join("super/sub/src")).unwrap();
        fs::write(
            root.join("super/sub/.git"),
            format!("gitdir: {}\n", modules.display()),
        )
        .unwrap();
        let i = inspect_at(&root, &root.join("super/sub/src"), None);
        assert!(i.sources.is_empty(), "{:?}", i.sources);
        assert!(i.reasons.is_empty(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn features_hooks_key_adds_external_hooks_reason() {
        let root = tmp_dir("features-hooks");
        let user = root.join("u");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("config.toml"), "[features]\nhooks = true\n").unwrap();
        let i = inspect(InspectInput {
            cwd: &root,
            env: &[],
            profile: None,
            args: &[],
            user_dir: Some(user.to_str().unwrap()),
            system_dir: Some(&root.join("system")),
        });
        assert!(
            i.reasons
                .iter()
                .any(|r| r.code == ReasonCode::ExternalHooks),
            "expected ExternalHooks for [features] hooks = true, got {:?}",
            i.reasons
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// M1 gate round 2, finding 10: a plugin's `hooks.json` that exists and
    /// can't be read (a folder here, mode 0000 below) is hooks outside Atrium.
    #[test]
    fn an_unreadable_plugin_hooks_file_downgrades() {
        let root = tmp_dir("plugin-hooks-unreadable");
        let user = root.join("u");
        for rel in ["hooks/hooks.json", "hooks.json"] {
            fs::create_dir_all(user.join("plugins/p").join(rel)).unwrap();
            let i = inspect_at(&root, &root, Some(&user));
            assert!(i.external_hooks(), "{rel}: {:?}", i.reasons);
            fs::remove_dir_all(user.join("plugins/p")).unwrap();
        }
        use std::os::unix::fs::PermissionsExt;
        let path = user.join("plugins/q/hooks/hooks.json");
        write(&path, PROBE_HOOKS);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_err() {
            let i = inspect_at(&root, &root, Some(&user));
            assert!(i.external_hooks(), "{:?}", i.reasons);
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    /// A folder entry that can't be listed fails closed: a rules folder
    /// gets `exec_rules`, a plugins folder `ExternalHooks`.
    #[test]
    fn a_folder_entry_that_errors_fails_closed() {
        let err = || Err(std::io::Error::from(ErrorKind::PermissionDenied));
        let dir = Path::new("/x/.codex/rules");
        let mut out = Inspection::default();
        rules_from_entries(&mut out, dir, std::iter::once(err()), &[]);
        assert!(out.exec_rules);
        assert_eq!(out.sources.len(), 1);

        let mut out = Inspection::default();
        plugins_from_entries(
            &mut out,
            Path::new("/x/.codex/plugins"),
            std::iter::once(err()),
            &[],
        );
        assert!(out.external_hooks(), "{:?}", out.reasons);
        assert_eq!(out.sources.len(), 1);

        // Readable entries alone change nothing.
        let mut out = Inspection::default();
        rules_from_entries(&mut out, dir, std::iter::empty(), &[]);
        plugins_from_entries(&mut out, dir, std::iter::empty(), &[]);
        assert!(!out.exec_rules && !out.external_hooks());
    }

    /// A Home thread (cwd = home, the user folder is `<home>/.codex`) reads
    /// the `rules/` and `plugins/` folders once.
    #[test]
    fn rules_and_plugins_are_read_once_for_a_home_thread() {
        let root = tmp_dir("rules-plugins-home");
        let user = root.join(".codex");
        write(&user.join("rules/a.rules"), "prefix_rule()\n");
        fs::create_dir_all(user.join("plugins/p")).unwrap();
        write(&user.join("plugins/p/plugin.json"), "{}");
        let i = inspect_at(&root, &root, Some(&user));
        let count = |suffix: &str| {
            i.sources
                .iter()
                .filter(|s| s.path.ends_with(suffix))
                .count()
        };
        assert_eq!(count(".codex/rules/a.rules"), 1, "{:?}", i.sources);
        assert_eq!(count(".codex/plugins/p"), 1, "{:?}", i.sources);
        let _ = fs::remove_dir_all(&root);
    }

    /// The project layers' `rules/` and `plugins/` are inspected as the
    /// user's are, the cwd's and every ancestor's.
    #[test]
    fn project_layers_rules_and_plugins_are_inspected() {
        let root = tmp_dir("rules-plugins-layers");
        let user = root.join("home/.codex");
        let repo = root.join("repo");
        let cwd = repo.join("sub");
        fs::create_dir_all(&cwd).unwrap();
        write(&repo.join(".codex/rules/outer.rules"), "prefix_rule()\n");
        write(&cwd.join(".codex/rules/inner.rules"), "prefix_rule()\n");
        write(&repo.join(".codex/plugins/pp/hooks.json"), "{}");
        let i = inspect_at(&root, &cwd, Some(&user));
        for suffix in [
            "repo/.codex/rules/outer.rules",
            "sub/.codex/rules/inner.rules",
        ] {
            assert!(
                i.sources.iter().any(|s| s.path.ends_with(suffix)),
                "{suffix}: {:?}",
                i.sources
            );
        }
        assert!(i.exec_rules);
        assert!(
            i.sources.iter().any(|s| s.kind == ConfigSourceKind::Plugin
                && s.path.ends_with("repo/.codex/plugins/pp")),
            "{:?}",
            i.sources
        );
        assert!(i.external_hooks(), "{:?}", i.reasons);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rules_and_plugins_are_recorded_from_home_as_uninspected() {
        let root = tmp_dir("rules-plugins");
        let home = root.join("home");
        let codex = home.join(".codex");
        let rules = codex.join("rules");
        let plugin = codex.join("plugins").join("sample-plugin");
        let work = root.join("work");
        fs::create_dir_all(&rules).unwrap();
        fs::create_dir_all(plugin.join("hooks")).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::write(
            rules.join("default.rules"),
            "prefix_rule(pattern=[\"git\"], decision=\"allow\")\n",
        )
        .unwrap();
        fs::write(plugin.join("hooks").join("hooks.json"), "{\"hooks\":{}}").unwrap();

        let env = vec![("HOME".to_owned(), home.display().to_string())];
        let i = inspect(InspectInput {
            cwd: &work,
            env: &env,
            profile: None,
            args: &[],
            user_dir: None,
            system_dir: Some(&root.join("system")),
        });
        let rule_src = i
            .sources
            .iter()
            .find(|s| s.path.ends_with(".codex/rules/default.rules"))
            .expect("rules file source recorded");
        assert_eq!(rule_src.kind, ConfigSourceKind::Other);
        assert!(!rule_src.inspected);
        assert!(rule_src.sha256.is_some());
        assert!(i.exec_rules, "a .rules file under $CODEX_HOME/rules");
        assert!(i.external_hooks(), "a plugin that ships hooks.json");

        let plugin_src = i
            .sources
            .iter()
            .find(|s| s.kind == ConfigSourceKind::Plugin && s.path.ends_with("sample-plugin"))
            .expect("plugin dir source recorded");
        assert!(!plugin_src.inspected);
        assert!(plugin_src.sha256.is_some());
        assert!(
            i.reasons
                .iter()
                .any(|r| r.code == ReasonCode::ExternalHooks)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
