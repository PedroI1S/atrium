use super::*;
use atrium_protocol::limits::*;
use toml::Value;

struct Parser<'a> {
    text: &'a str,
    spans: std::collections::HashMap<Vec<String>, usize>,
    scope: Vec<String>,
    errors: Vec<ConfigError>,
}
impl Parser<'_> {
    fn error(&mut self, key: &str, message: impl Into<String>) {
        if self.errors.len() >= MAX_CONFIG_ERRORS {
            return;
        }
        let mut message = message.into();
        if message.len() > MAX_CONFIG_ERROR_BYTES {
            let mut end = MAX_CONFIG_ERROR_BYTES - 3;
            while !message.is_char_boundary(end) {
                end -= 1;
            }
            message.truncate(end);
            message.push('…');
        }
        let line = if key.is_empty() {
            None
        } else {
            let mut path = self.scope.clone();
            path.push(key.to_owned());
            self.spans
                .get(&path)
                .map(|start| self.text[..*start].bytes().filter(|b| *b == b'\n').count() as u32 + 1)
        };
        self.errors.push(ConfigError { line, message });
    }
    fn string(&mut self, key: &str, value: &Value) -> Option<String> {
        if let Some(s) = value.as_str() {
            Some(s.to_owned())
        } else {
            self.error(key, format!("{key} must be a string"));
            None
        }
    }
    fn check(&mut self, name: &str, value: &Value, prepare: bool) -> Option<CheckDef> {
        if !prepare
            && (name.is_empty()
                || name.len() > MAX_CHECK_NAME_BYTES
                || !name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                }))
        {
            self.error(name, "invalid check name");
        }
        let mut timeout_s = CHECK_DEFAULT_TIMEOUT.as_secs() as u32;
        let command = if !prepare && value.is_str() {
            self.string(name, value)
        } else if let Some(t) = value.as_table() {
            self.scope.push(name.to_owned());
            for key in t.keys() {
                if key != "command" && key != "timeout" {
                    self.error(key, format!("unknown key {key}"));
                }
            }
            let command = t.get("command").and_then(|v| self.string("command", v));
            if !t.contains_key("command") {
                self.scope.pop();
                self.error(name, format!("{name} requires command"));
                self.scope.push(name.to_owned());
            }
            if let Some(v) = t.get("timeout").and_then(Value::as_str) {
                let parsed = v
                    .get(..v.len().saturating_sub(1))
                    .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|n| n.parse::<u32>().ok())
                    .and_then(|n| {
                        n.checked_mul(match v.as_bytes().last() {
                            Some(b's') => 1,
                            Some(b'm') => 60,
                            Some(b'h') => 3600,
                            _ => 0,
                        })
                    });
                match parsed {
                    Some(n) if n > 0 && u64::from(n) <= CHECK_MAX_TIMEOUT.as_secs() => {
                        timeout_s = n
                    }
                    _ => self.error("timeout", "invalid timeout"),
                }
            } else {
                if t.contains_key("timeout") {
                    self.error("timeout", "missing or invalid timeout");
                } else {
                    self.scope.pop();
                    self.error(name, "missing or invalid timeout");
                    self.scope.push(name.to_owned());
                }
            }
            self.scope.pop();
            command
        } else {
            self.error(name, format!("{name} must be a check table"));
            None
        };
        command.map(|command| {
            if value.is_table() {
                self.scope.push(name.to_owned());
            }
            let location = if value.is_table() { "command" } else { name };
            if command.contains('\0') {
                self.error(location, "command contains NUL");
            }
            if command.len() > MAX_CHECK_COMMAND_BYTES {
                self.error(location, "command exceeds byte limit");
            }
            if value.is_table() {
                self.scope.pop();
            }
            CheckDef {
                name: name.to_owned(),
                command,
                timeout_s,
            }
        })
    }
}

pub(super) fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>> {
    let value = toml::from_str::<Value>(text).map_err(|e| {
        let mut message = e.message().to_owned();
        if message.len() > MAX_CONFIG_ERROR_BYTES {
            let mut n = MAX_CONFIG_ERROR_BYTES - 3;
            while !message.is_char_boundary(n) {
                n -= 1;
            }
            message.truncate(n);
            message.push('…');
        }
        vec![ConfigError {
            line: e
                .span()
                .map(|s| text[..s.start].bytes().filter(|b| *b == b'\n').count() as u32 + 1),
            message,
        }]
    })?;
    let mut p = Parser {
        text,
        spans: std::collections::HashMap::new(),
        scope: vec![],
        errors: vec![],
    };
    fn collect(
        table: &toml::de::DeTable<'_>,
        path: &mut Vec<String>,
        spans: &mut std::collections::HashMap<Vec<String>, usize>,
    ) {
        for (key, value) in table {
            path.push(key.get_ref().to_string());
            spans.insert(path.clone(), key.span().start);
            if let Some(table) = value.get_ref().as_table() {
                collect(table, path, spans);
            }
            path.pop();
        }
    }
    let spanned = toml::de::DeTable::parse(text).expect("already parsed TOML");
    collect(spanned.get_ref(), &mut vec![], &mut p.spans);
    let mut out = AtriumToml {
        checks: vec![],
        run_after: RunAfter::Manual,
        fail_fast: false,
        prepare: None,
        env: vec![],
        worktree: WorktreeConfig {
            dir: None,
            branch_prefix: "atrium/".into(),
            base: None,
        },
        merge: MergeMode::NoFf,
        notices: vec![],
    };
    for (section, value) in value.as_table().expect("TOML document is a table") {
        p.scope.clear();
        if !matches!(section.as_str(), "checks" | "worktree" | "merge") {
            if value.is_table()
                || value
                    .as_array()
                    .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_table))
            {
                out.notices.push(section.clone());
            } else {
                p.error(section, format!("unknown key {section}"));
            }
            continue;
        }
        let Some(table) = value.as_table() else {
            p.error(section, format!("{section} must be a table"));
            continue;
        };
        for (key, value) in table {
            p.scope = vec![section.clone()];
            match (section.as_str(), key.as_str()) {
                ("checks", "policy") => {
                    if let Some(policy) = value.as_table() {
                        for (key, value) in policy {
                            p.scope = vec![section.clone(), "policy".into()];
                            match key.as_str() {
                                "run_after" => match value.as_str() {
                                    Some("manual") => out.run_after = RunAfter::Manual,
                                    Some("turn") => out.run_after = RunAfter::Turn,
                                    Some("done") => out.run_after = RunAfter::Done,
                                    _ => p.error(key, "invalid run_after"),
                                },
                                "fail_fast" => match value.as_bool() {
                                    Some(v) => out.fail_fast = v,
                                    None => p.error(key, "fail_fast must be a boolean"),
                                },
                                "auto_fix_attempts" => out.notices.push(key.clone()),
                                _ => p.error(key, format!("unknown key {key}")),
                            }
                        }
                    } else {
                        p.error(key, "policy must be a table");
                    }
                }
                ("checks", "prepare") => out.prepare = p.check(key, value, true),
                ("checks", "env") => {
                    if let Some(env) = value.as_table() {
                        if env.len() > MAX_ENV_VARS {
                            p.error("", "too many env variables");
                        }
                        for (key, value) in env {
                            p.scope = vec![section.clone(), "env".into()];
                            if key.is_empty()
                                || key.contains(['=', '\0'])
                                || matches!(key.as_str(), "PATH" | "HOME" | "SHELL")
                                || ["LD_", "DYLD_", "ATRIUM_"]
                                    .iter()
                                    .any(|prefix| key.starts_with(prefix))
                            {
                                p.error(key, format!("refused env key {key}"));
                            }
                            if key.len() > MAX_TEXT_BYTES {
                                p.error(key, "env key exceeds byte limit");
                            }
                            if let Some(value) = p.string(key, value) {
                                if value.contains('\0') {
                                    p.error(key, "env value contains NUL");
                                }
                                if value.len() > MAX_TEXT_BYTES {
                                    p.error(key, "env value exceeds byte limit");
                                }
                                if let Err(variable) = validate_env(&value) {
                                    p.error(key, format!("unknown env variable {variable}"));
                                }
                                out.env.push((key.clone(), value));
                            }
                        }
                    } else {
                        p.error(key, "env must be a table");
                    }
                }
                ("checks", _) => {
                    if let Some(check) = p.check(key, value, false) {
                        out.checks.push(check);
                    }
                }
                ("worktree", "dir") => {
                    out.worktree.dir = p.string(key, value);
                    if out
                        .worktree
                        .dir
                        .as_ref()
                        .is_some_and(|s| !Path::new(s).is_absolute() && !s.starts_with("~/"))
                    {
                        p.error(key, "dir must be absolute or ~/…");
                    }
                }
                ("worktree", "branch_prefix") => {
                    if let Some(s) = p.string(key, value) {
                        out.worktree.branch_prefix = s;
                    }
                }
                ("worktree", "base") => out.worktree.base = p.string(key, value),
                ("worktree", "copy" | "setup" | "teardown") => out.notices.push(key.clone()),
                ("merge", "mode") => match value.as_str() {
                    Some("no-ff") => out.merge = MergeMode::NoFf,
                    Some("ff-only") => out.merge = MergeMode::FfOnly,
                    _ => p.error(key, "invalid merge mode"),
                },
                _ => p.error(key, format!("unknown key {key}")),
            }
        }
    }
    if out.checks.len() > MAX_CHECKS_PER_ROOT {
        p.error("", format!("at most {MAX_CHECKS_PER_ROOT} checks"));
    }
    for (key, value, limit) in [
        ("dir", out.worktree.dir.as_deref(), MAX_PATH_BYTES),
        ("base", out.worktree.base.as_deref(), MAX_REF_BYTES),
        (
            "branch_prefix",
            Some(out.worktree.branch_prefix.as_str()),
            MAX_REF_BYTES,
        ),
    ] {
        if value.is_some_and(|s| s.len() > limit) {
            p.scope = vec!["worktree".into()];
            p.error(key, format!("{key} exceeds byte limit"));
        }
    }
    out.notices.truncate(MAX_NOTICES);
    for notice in &mut out.notices {
        if notice.len() > MAX_TEXT_BYTES {
            let mut end = MAX_TEXT_BYTES - 3;
            while !notice.is_char_boundary(end) {
                end -= 1;
            }
            notice.truncate(end);
            notice.push('…');
        }
    }
    if p.errors.is_empty() {
        Ok(out)
    } else {
        Err(p.errors)
    }
}

fn validate_env(mut text: &str) -> Result<(), String> {
    while let Some(i) = text.find('$') {
        text = &text[i..];
        let Some(rest) = text.strip_prefix("${") else {
            return Err(text.to_owned());
        };
        let Some(end) = rest.find('}') else {
            return Err(rest.to_owned());
        };
        if !matches!(
            &rest[..end],
            "ATRIUM_SHARED_DIR" | "ATRIUM_WORKTREE" | "ATRIUM_ROOT" | "HOME"
        ) {
            return Err(rest[..end].to_owned());
        }
        text = &rest[end + 1..];
    }
    Ok(())
}
