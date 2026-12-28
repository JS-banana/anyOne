//! Shared test data, isolated homes and socket helpers.
pub(crate) use crate::io::daemon_fixture::{Binary, Embedded, RealDaemon};
use crate::{io, store};
use anyoned::protocol::{self, Message, Request, Size, Uuid};
use std::{
    fs::OpenOptions,
    io::Write,
    os::{unix::fs::PermissionsExt, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

#[path = "../tests/support/events.rs"]
mod events;
#[path = "../../anyoned/tests/support/poll.rs"]
mod poll;
pub(crate) use events::until;
#[path = "../../anyoned/tests/support/wire.rs"]
pub(crate) mod wire;
pub(crate) use wire::{recv, send};
#[path = "../tests/fixtures/pty.rs"]
pub(crate) mod pty;

// Six simultaneous sessions, with pi on both ends of the rotation.
pub(crate) const STREAMS: [(&str, &[u8]); 6] = [
    ("pi", pty::PI1),
    ("claude", pty::CLAUDE2),
    ("claude", pty::CLAUDE4),
    ("codex", pty::CODEX2),
    ("agy", pty::AGY2),
    ("pi", pty::PI1),
];

pub(crate) const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

pub(crate) fn uuid() -> Uuid {
    io::new_uuid().unwrap()
}

pub(crate) fn project(store: &mut store::Store, root: &Path, key: &str, name: &str) -> i64 {
    store
        .insert_project(&store::ProjectFields {
            key: key.into(),
            name: name.into(),
            // Match discover_project. A session can still use the original
            // /tmp spelling while the registered project lives in /private/tmp.
            root_path: root.canonicalize().unwrap().to_str().unwrap().into(),
            git_common_dir: None,
            sort_order: 0,
            created_at: 1,
        })
        .unwrap()
}

pub(crate) fn append(path: &Path, bytes: impl AsRef<[u8]>) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes.as_ref())
        .unwrap();
}

pub(crate) fn session_marker_child(uuid: &str) -> Child {
    // Apple's platform binaries hide their environments from KERN_PROCARGS2.
    // Use the same unrestricted test executable as the fake old process.
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "observe::tests::session_marker_child_fixture",
        ])
        .env_clear()
        .env("ANYONE_SESSION_ID", uuid)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

pub(crate) fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("at.")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap()
}

#[track_caller]
pub(crate) fn eventually(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    poll::until(deadline, Duration::from_millis(2), || done().then_some(()))
        .expect("condition did not become true");
}

pub(crate) fn hello(client_version: &str) -> Request {
    Request::Hello {
        request_id: 1,
        protocol: protocol::VERSION,
        client_version: client_version.into(),
    }
}

pub(crate) fn request(peer: &mut UnixStream) -> Request {
    Request::decode(&wire::read_frame(peer).unwrap()).unwrap()
}

pub(crate) fn respond(peer: &mut UnixStream, message: Message) {
    peer.write_all(&message.encode().unwrap()).unwrap();
}
