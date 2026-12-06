use serde_json::{Map, Value};
use std::fs::File;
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
    pub(crate) fn status_line(self) -> Option<Map<String, Value>> {
        fn read(path: &Path) -> Option<Value> {
            let file = File::options()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .ok()?;
            if !file.metadata().ok()?.is_file() {
                return None;
            }
            let mut value: Value = serde_json::from_reader(std::io::BufReader::new(file)).ok()?;
            value.as_object_mut()?.remove("statusLine")
        }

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
