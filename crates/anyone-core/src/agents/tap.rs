use super::{
    AgentKind, data_directory,
    settings::{MANAGED_CLAUDE, Settings, configured_command},
};
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(crate) fn tap_executable(anyoned: &Path) -> PathBuf {
    anyoned
        .ancestors()
        .skip(1)
        .filter(|path| path.extension().is_some_and(|extension| extension == "app"))
        .last()
        .map_or_else(
            || anyoned.with_file_name("anyone"),
            |app| app.join("Contents/Helpers/anyone"),
        )
}

pub(crate) struct TapInvocation<'a> {
    home: &'a Path,
    executable: Option<&'a Path>,
    managed: &'a Path,
}

impl<'a> TapInvocation<'a> {
    pub(crate) fn new(home: &'a Path, executable: Option<&'a Path>) -> Self {
        Self {
            home,
            executable,
            managed: Path::new(MANAGED_CLAUDE),
        }
    }

    #[cfg(test)]
    pub(super) fn with_managed(mut self, managed: &'a Path) -> Self {
        self.managed = managed;
        self
    }

    pub(super) fn add_settings(
        &self,
        argv: &mut Vec<OsString>,
        kind: AgentKind,
        extra_args: &[String],
        env: &[(OsString, OsString)],
        cwd: &Path,
    ) {
        if !matches!(kind, AgentKind::Claude | AgentKind::Agy) {
            crate::diag::report(
                crate::diag::Stage::StatusLine,
                &format_args!("skipped for {}", kind.as_str()),
                None,
            );
            return;
        }
        if let Some(flag) = ["--settings", "--setting-sources"]
            .into_iter()
            .find(|flag| {
                extra_args.iter().any(|argument| {
                    argument.as_str() == *flag
                        || argument
                            .strip_prefix(flag)
                            .is_some_and(|rest| rest.starts_with('='))
                })
            })
        {
            crate::diag::report(
                crate::diag::Stage::StatusLine,
                &format_args!("skipped because the launch profile supplies {flag}"),
                None,
            );
            return;
        }
        let executable = self
            .executable
            .filter(|path| path.is_absolute())
            .filter(|path| {
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            });
        let (Some(executable), Some(home)) = (
            executable.and_then(Path::to_str),
            self.home.to_str().filter(|_| self.home.is_absolute()),
        ) else {
            crate::diag::report(
                crate::diag::Stage::StatusLine,
                &"skipped because the bundled tap or workspace path is unavailable",
                None,
            );
            return;
        };
        let data = data_directory(kind, env, cwd);
        let user_dir = data.as_deref();
        let settings = if kind == AgentKind::Claude {
            Settings::Claude {
                managed: self.managed,
                project: cwd,
                user_dir,
            }
        } else {
            Settings::Agy { user_dir }
        };
        let agy = kind == AgentKind::Agy;
        let configured = settings.status_line(Some(1024 * 1024)).unwrap_or_default();
        let mut status = Map::new();
        for (key, value) in &configured {
            let display = match (kind, key.as_str()) {
                (_, "padding") => value.is_u64(),
                (AgentKind::Claude, "refreshInterval") => {
                    value.as_u64().is_some_and(|seconds| seconds > 0)
                }
                (AgentKind::Agy, "enabled" | "stack_with_default") => value.is_boolean(),
                _ => false,
            };
            if display {
                status.insert(key.clone(), value.clone());
            }
        }
        if agy && configured_command(&configured, true).is_none() {
            status.insert("stack_with_default".into(), Value::Bool(true));
        }
        status.insert("type".into(), Value::from("command"));
        status.insert(
            "command".into(),
            Value::from(format!(
                "{} tap {} --home {}",
                sh_quote(executable),
                kind.as_str(),
                sh_quote(home),
            )),
        );
        argv.extend([
            "--settings".into(),
            serde_json::json!({"statusLine": status}).to_string().into(),
        ]);
    }
}

fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
