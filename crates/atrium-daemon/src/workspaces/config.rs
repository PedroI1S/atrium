//! Every caller, including enqueue, gets one bounded read of the main
//! checkout. The text, digest, parsed commands and trust refer to those
//! same bytes. A trusted hash is never copied from a cached summary.
use super::*;
use atrium_checks::AtriumToml;
use rustix::fs::{Mode, OFlags, open, openat};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

pub(crate) struct Loaded {
    pub(crate) file: ConfigFile,
    pub(crate) parsed: Option<AtriumToml>,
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
    dir: Arc<File>,
    git: std::fs::Metadata,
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
        let dir = Arc::new(open_dir().map_err(|_| invalid("Root unavailable"))?);
        let git = std::fs::symlink_metadata(path.join(".git"))
            .map_err(|_| invalid("Expected a git checkout"))?;
        if !git.is_file() && !git.is_dir() {
            return Err(invalid("Invalid .git entry"));
        }
        Ok(Self {
            path: path.into(),
            dir,
            git,
        })
    }

    pub(super) fn verify(&self) -> Result<(), Failure> {
        let changed = || failure(ErrorCode::Precondition, "Checkout changed during probe");
        let now = Self::open(&self.path).map_err(|_| changed())?;
        let identity = |m: &std::fs::Metadata| (m.dev(), m.ino());
        let directory = |f: &File| f.metadata().map(|m| identity(&m)).map_err(|_| changed());
        if directory(&self.dir)? != directory(&now.dir)?
            || identity(&self.git) != identity(&now.git)
            || (self.git.is_file()
                && (self.git.ctime(), self.git.ctime_nsec())
                    != (now.git.ctime(), now.git.ctime_nsec()))
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn read(root: &RootRecord, dir: &File) -> io::Result<Loaded> {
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
        trusted: parsed.is_some() && root.trusted_sha256.as_ref() == Some(&sha256),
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
pub(super) async fn load(root: &RootRecord, checkout: &Checkout) -> Result<Loaded, Failure> {
    let root = root.clone();
    let dir = checkout.dir.clone();
    timeout(
        COMMAND_DEADLINE,
        tokio::task::spawn_blocking(move || read(&root, &dir)),
    )
    .await
    .map_err(|_| deadline())?
    .map_err(internal)?
    .map_err(|e| failure(ErrorCode::Precondition, e.to_string()))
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
    validate_id(&id.0, "rt_")?;
    let lookup = |w: WorkspaceRecord| {
        w.roots
            .into_iter()
            .find(|r| &r.root_id == id)
            .ok_or_else(unknown)
    };
    let root = {
        let edit = inner.ws.edit(inner).await?;
        lookup(edit.workspace(ws).await?)?
    };
    let checkout = Checkout::open(&root.path)?;
    discovery::verify(inner, &root, until).await?;
    let edit = inner.ws.edit(inner).await?;
    let current = lookup(edit.workspace(ws).await?)?;
    let loaded = load(&current, &checkout).await?;
    checkout.verify()?;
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
