use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const ID: &str = "31086e4d-74f8-4d5a-8440-4a8bffcd7082";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "anyone-tap-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("home/.gemini/antigravity-cli")).unwrap();
        fs::create_dir_all(root.join("app/run")).unwrap();
        fs::create_dir(root.join("claude")).unwrap();
        Self(root)
    }

    fn settings(&self, line: Value) {
        fs::write(
            self.0.join("home/.gemini/antigravity-cli/settings.json"),
            json!({"statusLine":line}).to_string(),
        )
        .unwrap();
    }

    fn run(&self, input: &[u8], id: Option<&str>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_anyone"));
        command
            .args(["tap", "agy", "--home"])
            .arg(self.0.join("app"))
            .env_clear()
            .env("HOME", self.0.join("home"))
            .env("CLAUDE_CONFIG_DIR", self.0.join("claude"))
            .env("ANYONE_HOME", self.0.join("app"))
            .env("TAP_TEST_MARKER", "parent environment")
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(id) = id {
            command.env("ANYONE_SESSION_ID", id);
        }
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        std::thread::scope(|scope| {
            let feeder = scope.spawn(move || stdin.write_all(input).unwrap());
            let result = child.wait_with_output().unwrap();
            feeder.join().unwrap();
            result
        })
    }

    fn delivery(&self) -> PathBuf {
        self.0.join("app/run/tap").join(format!("{ID}.json"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn forwards_bytes_environment_cwd_output_and_exit_status() {
    let tap = Fixture::new();
    tap.settings(json!({"type":"command", "command": "printf '%s\\n' \"$TAP_TEST_MARKER\" >&2; pwd >&2; /bin/cat; exit 42"}));
    let bytes = b" \x00\xff\n{\"anything\": 1 }\n";
    let output = tap.run(bytes, Some(ID));
    assert_eq!(output.stdout, bytes);
    assert_eq!(
        output.stderr,
        format!(
            "parent environment\n{}\n",
            tap.0.canonicalize().unwrap().display()
        )
        .as_bytes()
    );
    assert_eq!(output.status.code(), Some(42));
    tap.settings(json!({"type":"command", "command": "kill -TERM $$"}));
    assert_eq!(tap.run(b"", None).status.code(), Some(128 + libc::SIGTERM));
}

#[test]
fn only_allowlisted_fields_are_delivered_and_replacement_is_atomic() {
    let tap = Fixture::new();
    let input = br#"{"session_id":"vendor-id","model":{"id":"gemini","display_name":"Gemini","effort":"medium"},"quota":{"gemini-5h":{"remaining_fraction":0.75,"reset_time":"2026-12-06T00:00:00Z","email":"private@example.com"},"gemini-weekly":{"remaining_fraction":0.8,"reset_time":false},"other":{"remaining_fraction":0}},"email":"private@example.com","prompt":"PRIVATE PROMPT"}"#;
    let output = tap.run(input, Some(ID));
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let path = tap.delivery();
    let first = fs::metadata(&path).unwrap();
    assert_eq!(first.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let raw = fs::read_to_string(&path).unwrap();
    let mut body: Value = serde_json::from_str(&raw).unwrap();
    assert!(
        body.as_object_mut()
            .unwrap()
            .remove("at_ms")
            .unwrap()
            .as_i64()
            .unwrap()
            > 0
    );
    assert_eq!(
        body,
        json!({"v":1,"kind":"agy","session_id":"vendor-id","model":"gemini","effort":"medium","quota":{"gemini-5h":{"remaining_fraction":0.75,"reset_time":"2026-12-06T00:00:00Z"},"gemini-weekly":{"remaining_fraction":0.8}}})
    );
    assert!(!raw.contains("private@example.com") && !raw.contains("PRIVATE PROMPT"));
    let mut old = fs::File::open(&path).unwrap();
    assert!(
        tap.run(br#"{"session_id":"second"}"#, Some(ID))
            .status
            .success()
    );
    assert_ne!(first.ino(), fs::metadata(&path).unwrap().ino());
    assert!(fs::read_to_string(&path).unwrap().contains("second"));
    use std::io::Read;
    let mut still_first = String::new();
    old.read_to_string(&mut still_first).unwrap();
    assert_eq!(still_first, raw);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn delivery_failures_and_oversized_stdin_preserve_the_user_command() {
    let tap = Fixture::new();
    tap.settings(json!({"type":"command", "command": "/bin/cat"}));
    let json = br#"{"session_id":"vendor-id"}"#;
    let mut large = json.to_vec();
    large.resize(2 * 1024 * 1024, b' ');
    assert_eq!(tap.run(&large, Some(ID)).stdout, large);
    for id in [
        None,
        Some("../../outside"),
        Some("31086e4d-74f8-4d5a-8440-4a8bffcd708!"),
    ] {
        assert_eq!(tap.run(json, id).stdout, json);
    }
    assert!(!tap.delivery().exists());
    fs::remove_dir(tap.0.join("app/run")).unwrap();
    assert_eq!(tap.run(json, Some(ID)).stdout, json);
    assert!(!tap.0.join("app/run").exists());
}

#[test]
fn disabled_recursive_or_missing_status_line_is_silent() {
    let tap = Fixture::new();
    for config in [
        Value::Null,
        json!({"type":"command","enabled":false,"command":"echo disabled"}),
        json!({"type":"command","command":"anyone tap agy --home /not-run"}),
        json!({"type":"other","command":"echo unsupported"}),
    ] {
        tap.settings(config);
        let output = tap.run(b"{}", None);
        assert!(output.status.success());
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
}

#[test]
fn agy_default_type_runs_wrapped_command_and_guard_stops_the_nested_tap() {
    let tap = Fixture::new();
    let wrapper = tap.0.join("wrapper.sh");
    fs::write(&wrapper, format!(
        "#!/bin/sh\nset -eu\ntest \"$ANYONE_TAP_ACTIVE\" = 1\nprintf '%s' '{{\"session_id\":\"nested\"}}' | '{}' tap agy --home \"$ANYONE_HOME\"\nprintf outer:\n/bin/cat\n",
        env!("CARGO_BIN_EXE_anyone"),
    )).unwrap();
    tap.settings(json!({"command":format!("/bin/sh '{}'", wrapper.display())}));
    let output = tap.run(br#"{"session_id":"outer"}"#, Some(ID));
    assert!(output.status.success());
    assert_eq!(output.stdout, br#"outer:{"session_id":"outer"}"#);
    assert!(output.stderr.is_empty());
    let delivery: Value = serde_json::from_slice(&fs::read(tap.delivery()).unwrap()).unwrap();
    assert_eq!(delivery["session_id"], "outer");
}
