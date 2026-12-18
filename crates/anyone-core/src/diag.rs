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
    /// Resolving the anyOne home directory.
    Home,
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
            Self::Home => "home",
            Self::Workspace => "workspace",
            Self::Command => "command",
            Self::TerminalColors => "terminal-colors",
            Self::StatusLine => "status-line",
            Self::Quota => "quota",
            Self::Git => "git",
        }
    }
}

type Sink = Arc<dyn Fn(&str) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// Replaces the receiver of all later records. The app installs one at launch.
pub(crate) fn set_sink(sink: Option<Sink>) {
    *SINK.write().unwrap_or_else(|poison| poison.into_inner()) = sink;
}

pub(crate) fn report(stage: Stage, class: &dyn fmt::Display, code: Option<i32>) {
    let sink = SINK
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    // Format only when someone listens; call outside the lock so a sink may report.
    if let Some(sink) = sink {
        sink(&format(stage, class, code));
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

    /// Collects records from every test in this process. Assert with a
    /// stage and class that only the asserting test produces.
    pub(crate) fn recorded() -> &'static Mutex<Vec<String>> {
        static RECORDS: OnceLock<&'static Mutex<Vec<String>>> = OnceLock::new();
        RECORDS.get_or_init(|| {
            let records: &'static Mutex<Vec<String>> = Box::leak(Box::default());
            set_sink(Some(Arc::new(|text: &str| {
                records.lock().unwrap().push(text.to_owned());
            })));
            records
        })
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
        let records = records.lock().unwrap();
        assert!(records.contains(&"home: not a directory".to_owned()));
        assert!(records.contains(&"home: permission denied (errno 13)".to_owned()));
        assert!(records.contains(&"home: fixed label".to_owned()));
        assert!(!records.iter().any(|record| record.contains("/Users/")));
    }
}
