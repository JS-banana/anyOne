use super::{
    AgentKind, data_directory,
    settings::{MANAGED_CLAUDE, Settings},
};
use serde_json::Value;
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
            eprintln!(
                "anyone: skipping statusLine injection for {}",
                kind.as_str()
            );
            return;
        }
        if extra_args
            .iter()
            .any(|arg| arg == "--settings" || arg.starts_with("--settings="))
        {
            eprintln!(
                "anyone: skipping statusLine injection because the launch profile supplies --settings"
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
            eprintln!(
                "anyone: skipping statusLine injection because the bundled tap or workspace path is unavailable"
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
        let mut status = settings.status_line().unwrap_or_default();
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
