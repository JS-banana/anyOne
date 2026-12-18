//! Diagnostics the app may write to the system log (03 §10).
//!
//! A record is a stage, an error class and an optional system error code. A
//! class is a fixed label, an `io::ErrorKind`, or a `state::Error` whose
//! `Display` keeps to the same rule. Paths, input, environment values and raw
//! error text from other programs or SQLite are never recorded.

use std::{
    fmt, io,
    sync::{Arc, RwLock},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Connecting or handshaking with an existing or freshly started daemon.
    DaemonConnect,
    /// Starting the daemon through LaunchServices or posix_spawn.
    DaemonStart,
    /// Wrapping an accepted daemon connection for the IO thread.
    DaemonSocket,
    /// A request the daemon answered with an unmapped error code.
    DaemonRequest,
    /// Reading from or writing to a connected daemon.
    DaemonRead,
    DaemonWrite,
    /// Resolving the anyOne home directory.
    Home,
    /// Opening the workspace: home checks, the instance lock and the store.
    WorkspaceOpen,
    /// A workspace warning that reached the app.
    Workspace,
    /// A workspace command that failed.
    Command,
    TerminalColors,
    StatusLine,
    Quota,
    Git,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Self::DaemonConnect => "daemon-connect",
            Self::DaemonStart => "daemon-start",
            Self::DaemonSocket => "daemon-socket",
            Self::DaemonRequest => "daemon-request",
            Self::DaemonRead => "daemon-read",
            Self::DaemonWrite => "daemon-write",
            Self::Home => "home",
            Self::WorkspaceOpen => "workspace-open",
            Self::Workspace => "workspace",
            Self::Command => "command",
            Self::TerminalColors => "terminal-colors",
            Self::StatusLine => "status-line",
            Self::Quota => "quota",
            Self::Git => "git",
        }
    }
}

/// `Notice` marks an expected skip worth knowing about; `Error` a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Notice,
    Error,
}

type Sink = Arc<dyn Fn(Level, &str) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// Replaces the receiver of all later records. The app installs one at launch.
pub(crate) fn set_sink(sink: Option<Sink>) {
    *SINK.write().unwrap_or_else(|poison| poison.into_inner()) = sink;
}

pub(crate) fn report(stage: Stage, class: &dyn fmt::Display, code: Option<i32>) {
    emit(Level::Error, stage, class, code);
}

pub(crate) fn note(stage: Stage, class: &dyn fmt::Display) {
    emit(Level::Notice, stage, class, None);
}

fn emit(level: Level, stage: Stage, class: &dyn fmt::Display, code: Option<i32>) {
    let sink = SINK
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    // Format only when someone listens; call outside the lock so a sink may report.
    if let Some(sink) = sink {
        sink(level, &format(stage, class, code));
    }
}

/// Keeps the kind and errno only. A custom `io::Error` message can carry a
/// path or another program's output.
pub(crate) fn report_io(stage: Stage, error: &io::Error) {
    report(stage, &error.kind(), error.raw_os_error());
}

fn format(stage: Stage, class: &dyn fmt::Display, code: Option<i32>) -> String {
    match code {
        Some(code) => format!("{}: {class} (errno {code})", stage.as_str()),
        None => format!("{}: {class}", stage.as_str()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    /// Starts collecting records from every test in this process. Call it
    /// before the code under test reports, then read with [`snapshot`] and
    /// assert on a stage and class only that test produces.
    pub(crate) fn recorded() -> &'static Mutex<Vec<(Level, String)>> {
        static RECORDS: OnceLock<&'static Mutex<Vec<(Level, String)>>> = OnceLock::new();
        RECORDS.get_or_init(|| {
            let records: &'static Mutex<Vec<(Level, String)>> = Box::leak(Box::default());
            set_sink(Some(Arc::new(|level, text: &str| {
                let mut records = records.lock().unwrap_or_else(|poison| poison.into_inner());
                records.push((level, text.to_owned()));
            })));
            records
        })
    }

    /// Copies the records so a failing assertion cannot poison the collector.
    pub(crate) fn snapshot(records: &Mutex<Vec<(Level, String)>>) -> Vec<(Level, String)> {
        records
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    pub(crate) fn has(records: &[(Level, String)], level: Level, text: &str) -> bool {
        records.iter().any(|(l, t)| *l == level && t == text)
    }

    #[test]
    fn records_keep_the_stage_class_and_errno_but_not_custom_messages() {
        let records = recorded();
        report_io(
            Stage::Home,
            &io::Error::new(io::ErrorKind::NotADirectory, "/Users/someone/.anyone"),
        );
        report_io(Stage::Home, &io::Error::from_raw_os_error(libc::EACCES));
        report(Stage::Home, &"fixed label", None);
        note(Stage::Home, &"expected skip");
        let records = snapshot(records);
        assert!(has(&records, Level::Error, "home: not a directory"));
        assert!(has(
            &records,
            Level::Error,
            "home: permission denied (errno 13)"
        ));
        assert!(has(&records, Level::Error, "home: fixed label"));
        assert!(has(&records, Level::Notice, "home: expected skip"));
        assert!(!records.iter().any(|(_, text)| text.contains("/Users/")));
    }
}
