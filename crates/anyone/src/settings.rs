use serde_json::{Map, Value};
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(crate) const MANAGED_CLAUDE: &str =
    "/Library/Application Support/ClaudeCode/managed-settings.json";

pub(crate) enum Settings<'a> {
    Claude {
        managed: &'a Path,
        project: &'a Path,
        user_dir: Option<&'a Path>,
    },
    Agy {
        user_dir: Option<&'a Path>,
    },
}

impl Settings<'_> {
    pub(crate) fn status_line(self, max_bytes: Option<u64>) -> Option<Map<String, Value>> {
        let read = |path: &Path| -> Option<Value> {
            let file = File::options()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .ok()?;
            let metadata = file.metadata().ok()?;
            if !metadata.is_file() || max_bytes.is_some_and(|max| metadata.len() > max) {
                return None;
            }
            let mut reader = BufReader::new(file.take(max_bytes.map_or(u64::MAX, |max| max + 1)));
            let mut value: Value = serde_json::from_reader(&mut reader).ok()?;
            if reader.get_ref().limit() == 0 {
                return None;
            }
            value.as_object_mut()?.remove("statusLine")
        };

        let value = match self {
            Self::Claude {
                managed,
                project,
                user_dir,
            } => read(managed)
                .or_else(|| read(&project.join(".claude/settings.local.json")))
                .or_else(|| read(&project.join(".claude/settings.json")))
                .or_else(|| read(&user_dir?.join("settings.json"))),
            Self::Agy { user_dir } => read(&user_dir?.join("settings.json")),
        }?;
        match value {
            Value::Object(object) => Some(object),
            _ => None,
        }
    }
}

pub(crate) fn configured_command(status: &Map<String, Value>, agy: bool) -> Option<&str> {
    let supported = match status.get("type") {
        Some(kind) => kind.as_str() == Some("command"),
        None => agy,
    };
    supported.then_some(())?;
    status
        .get("command")?
        .as_str()
        .filter(|command| !command.trim().is_empty())
}
