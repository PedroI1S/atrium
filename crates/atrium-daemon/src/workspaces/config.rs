//! Every caller, including enqueue, gets one bounded read of the main
//! checkout. The text, digest, parsed commands and trust refer to those
//! same bytes. A trusted hash is never copied from a cached summary.
use super::*;
use atrium_checks::AtriumToml;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

pub(crate) struct Loaded {
    pub(crate) file: ConfigFile,
    pub(crate) parsed: Option<AtriumToml>,
}

impl Loaded {
    fn apply_trust(&mut self, root: &RootRecord) {
        if let ConfigState::Present {
            trusted, sha256, ..
        } = &mut self.file.state
        {
            *trusted = self.parsed.is_some() && root.trusted_sha256.as_ref() == Some(sha256);
        }
    }
}

fn empty(state: ConfigState) -> Loaded {
    Loaded {
        file: ConfigFile {
            text: None,
            sha256: None,
            state,
        },
        parsed: None,
    }
}

/// Pin the checkout before asking git about it, and read relative to
/// that same descriptor. A concurrent replacement of the directory or
/// its .git entry invalidates the probe, including a separate gitdir file.
pub(super) struct Checkout {
    path: PathBuf,
    dir: File,
    git: File,
    gitfile_changed: Option<(i64, i64)>,
    gitfile: Option<Vec<u8>>,
}

impl Checkout {
    pub(super) fn open(path: &Path) -> Result<Self, Failure> {
        let open_dir = || -> io::Result<_> {
            let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
            let mut dir = open("/", flags, Mode::empty())?;
            for part in path.components().skip(1) {
                if !matches!(part, std::path::Component::Normal(_)) {
                    return Err(io::Error::other("Invalid root"));
                }
                dir = openat(&dir, part.as_os_str(), flags, Mode::empty())?;
            }
            Ok(File::from(dir))
        };
        Self::from_dir(path, open_dir().map_err(|_| invalid("Root unavailable"))?)
    }

    fn from_dir(path: &Path, dir: File) -> Result<Self, Failure> {
        // Keep the descriptor for both files and directories so the inode
        // can't be recycled between the two probes.
        let bad = |_| invalid("Invalid .git entry");
        let entry = statat(&dir, ".git", AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| invalid("Expected a git checkout"))?;
        if !matches!(
            FileType::from_raw_mode(entry.st_mode),
            FileType::RegularFile | FileType::Directory
        ) {
            return Err(invalid("Invalid .git entry"));
        }
        let git = File::from(
            openat(
                &dir,
                ".git",
                OFlags::RDONLY
                    | OFlags::NOFOLLOW
                    | OFlags::CLOEXEC
                    | OFlags::NONBLOCK
                    | OFlags::NOCTTY,
                Mode::empty(),
            )
            .map_err(|_| invalid("Expected a git checkout"))?,
        );
        let meta = git.metadata().map_err(bad)?;
        if (entry.st_dev as u64, entry.st_ino as u64) != (meta.dev(), meta.ino()) {
            return Err(invalid("Changing .git entry"));
        }
        let gitfile = if meta.is_dir() {
            None
        } else {
            const LIMIT: u64 = 1024 * 1024;
            if !meta.is_file() || meta.len() > LIMIT {
                return Err(invalid("Invalid .git entry"));
            }
            let mut bytes = Vec::new();
            (&git)
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(bad)?;
            if bytes.len() as u64 != meta.len() {
                return Err(invalid("Changing .git entry"));
            }
            Some(bytes)
        };
        Ok(Self {
            path: path.into(),
            dir,
            git,
            gitfile_changed: meta.is_file().then(|| (meta.ctime(), meta.ctime_nsec())),
            gitfile,
        })
    }

    pub(super) fn verify(&self) -> Result<(), Failure> {
        let changed = || failure(ErrorCode::Precondition, "Checkout changed during probe");
        let now = Self::open(&self.path).map_err(|_| changed())?;
        let identity = |m: &std::fs::Metadata| (m.dev(), m.ino());
        let pinned = |f: &File| f.metadata().map(|m| identity(&m)).map_err(|_| changed());
        if pinned(&self.dir)? != pinned(&now.dir)?
            || pinned(&self.git)? != pinned(&now.git)?
            || self.gitfile_changed != now.gitfile_changed
            || self.gitfile != now.gitfile
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn read(dir: &File) -> io::Result<Loaded> {
    let fd = match openat(
        dir,
        "atrium.toml",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(empty(ConfigState::Missing)),
        Err(e) => return Err(e.into()),
    };
    let f = File::from(fd);
    let before = f.metadata()?;
    if !before.is_file() {
        return Err(io::Error::other("Expected a regular atrium.toml"));
    }
    let limit = ATRIUM_TOML_MAX_BYTES as u64;
    if before.len() > limit {
        return Ok(empty(ConfigState::TooLarge {
            bytes: before.len(),
        }));
    }
    let mut bytes = Vec::new();
    (&f).take(limit + 1).read_to_end(&mut bytes)?;
    let after = f.metadata()?;
    if after.len() > limit || bytes.len() as u64 > limit {
        return Ok(empty(ConfigState::TooLarge {
            bytes: after.len().max(bytes.len() as u64),
        }));
    }
    if after.len() != bytes.len() as u64
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(io::Error::other("Configuration changed during read"));
    }
    let sha256 = atrium_checks::sha256_hex(&bytes);
    let text = String::from_utf8(bytes).ok();
    let result = match &text {
        Some(s) => atrium_checks::parse(s),
        None => Err(vec![ConfigError {
            line: None,
            message: "atrium.toml is not UTF-8".into(),
        }]),
    };
    let (parsed, errors) = match result {
        Ok(t) => (Some(t), Vec::new()),
        Err(errors) => (None, errors),
    };
    let state = ConfigState::Present {
        trusted: false,
        sha256: sha256.clone(),
        errors,
        checks: parsed
            .iter()
            .flat_map(|t| &t.checks)
            .map(|c| c.name.clone())
            .collect(),
        notices: parsed
            .as_ref()
            .map(|t| t.notices.clone())
            .unwrap_or_default(),
        run_after: parsed.as_ref().map_or(RunAfter::Manual, |t| t.run_after),
    };
    Ok(Loaded {
        file: ConfigFile {
            sha256: text.as_ref().map(|_| sha256),
            text,
            state,
        },
        parsed,
    })
}

/// Only for roots just verified as the main checkout by discovery.
pub(super) fn load(checkout: &Checkout, root: &RootRecord) -> ConfigState {
    let Ok(mut loaded) = read(&checkout.dir) else {
        return ConfigState::Missing;
    };
    loaded.apply_trust(root);
    loaded.file.state
}

/// Shared by B and C. Use the returned Edit to persist the decision
/// (especially insert_run) before releasing it. Never enqueue from the
/// summary. Only Present { trusted:true, .. } authorizes check commands.
pub(crate) async fn current<'a>(
    inner: &'a Arc<Inner>,
    ws: &WorkspaceId,
    id: &RootId,
    until: Instant,
) -> Result<(Edit<'a>, Loaded), Failure> {
    current_with(inner, ws, id, until, read).await
}

async fn current_with<'a>(
    inner: &'a Arc<Inner>,
    ws: &WorkspaceId,
    id: &RootId,
    until: Instant,
    read_file: impl FnOnce(&File) -> io::Result<Loaded> + Send + 'static,
) -> Result<(Edit<'a>, Loaded), Failure> {
    validate_id(&id.0, "rt_")?;
    let lookup = |w: WorkspaceRecord| {
        w.roots
            .into_iter()
            .find(|r| &r.root_id == id)
            .ok_or_else(unknown)
    };
    let snapshot = || async {
        let edit = inner.ws.edit_until(inner, until).await?;
        let root = lookup(edit.workspace(ws).await?)?;
        Ok((edit, root))
    };
    let stop = inner.ws.stop_token();
    let (_, root) = before(stop, until, snapshot()).await?;
    let path = root.path.clone();
    let checkout = disk_at(&root.path, stop, until, move || Checkout::open(&path)).await?;
    discovery::verify(inner, &root, until).await?;
    let mut loaded = disk_at(&root.path, stop, until, move || {
        let loaded = read_file(&checkout.dir)
            .map_err(|e| failure(ErrorCode::Precondition, e.to_string()))?;
        checkout.verify()?;
        Ok(loaded)
    })
    .await?;
    let (edit, current) = before(stop, until, snapshot()).await?;
    if current.path != root.path || current.common_dir != root.common_dir {
        return Err(failure(ErrorCode::Precondition, "Repository changed"));
    }
    loaded.apply_trust(&current);
    available(inner, until)?;
    Ok((edit, loaded))
}

pub(super) async fn command(
    inner: &Arc<Inner>,
    ws: WorkspaceId,
    id: RootId,
    trust: Option<String>,
    until: Instant,
) -> Result<Value, Failure> {
    validate_id(&id.0, "rt_")?;
    if trust.as_ref().is_some_and(|s| !hex(s, 64)) {
        return Err(invalid("Invalid SHA-256"));
    }
    let (edit, mut loaded) = current(inner, &ws, &id, until).await?;
    let mut summary = edit.summary(&ws)?;
    let r = summary
        .roots
        .iter_mut()
        .find(|r| r.root_id == id)
        .ok_or_else(unknown)?;
    let answer = if let Some(hash) = trust {
        let ConfigState::Present { trusted, .. } = &mut loaded.file.state else {
            return Err(failure(ErrorCode::Precondition, "No usable configuration"));
        };
        if loaded.parsed.is_none() || loaded.file.sha256.as_ref() != Some(&hash) {
            return Err(failure(
                ErrorCode::Precondition,
                "Configuration changed or invalid",
            ));
        }
        edit.store()
            .set_trusted(&id, &hash)
            .await
            .map_err(store_failure)?;
        *trusted = true;
        json!(loaded.file.state)
    } else {
        json!(loaded.file)
    };
    if r.config != loaded.file.state {
        r.config = loaded.file.state;
        edit.post(ServerMessage::WorkspaceUpdated { workspace: summary });
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspaces::tests::start;

    #[test]
    fn gitfile_is_read_from_the_pinned_directory_and_compared_by_content() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".git"), "gitdir: old\n").unwrap();
        let dir = std::fs::File::open(&root).unwrap();
        let saved = root.with_file_name("saved");
        std::fs::rename(&root, &saved).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".git"), "gitdir: new\n").unwrap();
        let checkout = Checkout::from_dir(&root, dir).unwrap();
        assert_eq!(
            checkout.gitfile.as_deref(),
            Some(b"gitdir: old\n".as_slice())
        );
        let mut now = Checkout::open(&root).unwrap();
        std::fs::write(root.join(".git"), "gitdir: old\n").unwrap();
        // Model a same-inode, same-timestamp rewrite without relying on clock resolution.
        now.gitfile_changed = Checkout::open(&root).unwrap().gitfile_changed;
        assert_eq!(now.verify().unwrap_err().0, ErrorCode::Precondition);
        std::fs::write(root.join(".git"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(Checkout::open(&root).is_err());
    }

    #[tokio::test]
    async fn config_read_releases_edit_and_uses_the_latest_trust() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = dir.join("repo");
        assert!(
            timeout(
                COMMAND_DEADLINE,
                tokio::process::Command::new("git")
                    .args(["init", "-b", "main"])
                    .arg(&path)
                    .env_clear()
                    .env("HOME", &dir)
                    .env("PATH", std::env::var_os("PATH").unwrap())
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .kill_on_drop(true)
                    .output()
            )
            .await
            .unwrap()
            .unwrap()
            .status
            .success()
        );
        let daemon = start(&dir).await;
        let inner = &daemon.inner;
        let ws: WorkspaceSummary = serde_json::from_value(
            crate::workspaces::command(
                inner,
                DaemonCommand::AddWorkspace {
                    name: None,
                    roots: vec![path.display().to_string()],
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        let root = &ws.roots[0].root_id;
        let text = "[checks]\nx='true'";
        std::fs::write(path.join("atrium.toml"), text).unwrap();
        let hash = atrium_checks::sha256_hex(text.as_bytes());
        let runtime_thread = std::thread::current().id();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let until = Instant::now() + COMMAND_DEADLINE;
        let pending = current_with(inner, &ws.workspace_id, root, until, move |dir| {
            assert_ne!(std::thread::current().id(), runtime_thread);
            let result = read(dir);
            started.send(()).unwrap();
            wait.recv_timeout(COMMAND_DEADLINE).unwrap();
            result
        });
        let change = async {
            ready.await.unwrap();
            let guard = inner.ws.gate.try_lock().expect("read must not hold Edit");
            inner.ws.store.set_trusted(root, &hash).await.unwrap();
            drop(guard);
            std::fs::write(path.join("atrium.toml"), "[checks]\nx='false'").unwrap();
            release.send(()).unwrap();
        };
        let (snapshot, ()) = timeout(COMMAND_DEADLINE, async { tokio::join!(pending, change) })
            .await
            .unwrap();
        let (edit, loaded) = snapshot.unwrap();
        assert!(inner.ws.gate.try_lock().is_err());
        assert_eq!(loaded.file.text.as_deref(), Some(text));
        assert!(matches!(
            loaded.file.state,
            ConfigState::Present { trusted: true, sha256, .. } if sha256 == hash
        ));
        assert!(loaded.parsed.is_some());
        drop(edit);

        // Removal can also win during a read. The old root cannot authorize
        // a later decision even if its trusted bytes remain on disk.
        let owner = inner.clone();
        let id = ws.workspace_id.clone();
        let removed = root.clone();
        std::fs::write(path.join("atrium.toml"), text).unwrap();
        // The read has a thread that isn't the runtime's.
        let runtime = tokio::runtime::Handle::current();
        let result = current_with(
            inner,
            &ws.workspace_id,
            root,
            Instant::now() + COMMAND_DEADLINE,
            move |dir| {
                let loaded = read(dir);
                runtime.block_on(async {
                    let edit = owner.ws.edit(&owner).await.unwrap();
                    edit.store().remove_root(&id, &removed).await.unwrap();
                });
                loaded
            },
        )
        .await;
        assert!(matches!(result, Err((ErrorCode::UnknownTarget, _))));
        drop(result);
        daemon.stop(true);
        timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
    }
}
