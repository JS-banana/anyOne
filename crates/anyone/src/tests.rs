use super::{Kind, Settings, deliver, payload::Delivery, project_dir, status_command};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn agy_partner_buckets_are_whitelisted_before_delivery() {
    let input = json!({"email":"private@example.invalid","quota":{
        "gemini-5h":{"disabled":true,"remaining_fraction":0.4},
        "gemini-weekly":{"remaining_amount":25},
        "3p-5h":{"remaining_fraction":0.75,"secret":"redacted"},
        "3p-weekly":{"remaining_fraction":1,"reset_time":1796500000},
        "unrelated":{"remaining_fraction":0.875}
    }});
    let output = super::ingest::fields(true, &input).unwrap();
    assert_eq!(
        serde_json::to_value(output).unwrap(),
        json!({"kind":"agy","quota":{
            "gemini-5h":{"disabled":true},
            "3p-5h":{"remaining_fraction":0.75},"3p-weekly":{"remaining_fraction":1.0,"reset_time":1796500000}
        }})
    );
}

#[test]
fn claude_settings_first_defined_wins_and_directory_falls_back() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "anyone-settings-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    ));
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fs::create_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    let project = root.join("project");
    let user = root.join("user");
    let managed = root.join("managed.json");
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::create_dir(&user).unwrap();
    let command = || {
        status_command(
            Kind::Claude,
            Settings::Claude {
                managed: &managed,
                project: &project,
                user_dir: Some(&user),
            },
        )
    };
    for (path, name) in [
        (user.join("settings.json"), "user"),
        (project.join(".claude/settings.json"), "project"),
        (project.join(".claude/settings.local.json"), "local"),
        (managed.clone(), "managed"),
    ] {
        fs::write(
            path,
            json!({"statusLine":{"type":"command","command":name}}).to_string(),
        )
        .unwrap();
        assert_eq!(command().as_deref(), Some(name));
    }
    fs::write(&managed, b"broken").unwrap();
    assert_eq!(command().as_deref(), Some("local"));
    fs::write(&managed, br#"{"statusLine": null}"#).unwrap();
    assert_eq!(command(), None);

    assert_eq!(
        project_dir(Some(
            &json!({"workspace":{"project_dir":"/project"}, "cwd":"/cwd"})
        )),
        Some(Path::new("/project"))
    );
    assert_eq!(
        project_dir(Some(&json!({"workspace":{}, "cwd":"/cwd"}))),
        Some(Path::new("/cwd"))
    );
    assert_eq!(
        project_dir(Some(&json!({}))).unwrap_or(Path::new(".")),
        Path::new(".")
    );

    fs::create_dir(root.join("run")).unwrap();
    let delivery: Delivery =
        serde_json::from_value(json!({"kind":"claude", "v":1,"at_ms":1})).unwrap();
    let actual = fs::metadata(root.join("run")).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        deliver::write_for_uid(
            &root,
            "31086e4d-74f8-4d5a-8440-4a8bffcd7082",
            &delivery,
            actual.uid() ^ 1
        )
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(!root.join("run/tap").exists());
}

#[test]
fn direct_tap_without_a_wrapper_is_silent() {
    assert!(super::is_direct_tap("anyone tap agy --home /path"));
    assert!(super::is_direct_tap("/path/anyone tap"));
    assert!(!super::is_direct_tap("anyone tap; echo status"));
    assert!(!super::is_direct_tap("echo anyone tap"));
}

#[test]
fn claude_delivery_serializes_only_the_documented_status_fields() {
    let stdin = json!({
        "session_id":"fixture", "model":{"id":"opus", "display_name":"ignored"},
        "effort":{"level":"high", "email":"ignored"},
        "cost":{"total_cost_usd":0.75,"total_duration_ms":1000},
        "rate_limits":{
            "five_hour":{"used_percentage":20.5,"resets_at":1796500000,"other":"ignored"},
            "seven_day":{"used_percentage":41.2}, "spend_limit":{"used_usd":123}
        }, "email":"ignored", "prompt":"ignored",
    });
    let fields = super::ingest::fields(false, &stdin).unwrap();
    assert_eq!(
        serde_json::to_value(Delivery {
            v: 1,
            at_ms: 17,
            fields
        })
        .unwrap(),
        json!({
            "kind":"claude", "v":1, "at_ms":17, "session_id":"fixture", "model":{"id":"opus"},
            "effort":{"level":"high"}, "cost":{"total_cost_usd":0.75},
            "rate_limits":{"five_hour":{"used_percentage":20.5,"resets_at":1796500000},"seven_day":{"used_percentage":41.2}},
        })
    );
}

#[test]
fn delivery_discards_only_malformed_leaves_and_accepts_legacy_models() {
    let claude = json!({
        "session_id":1, "model":"claude-legacy", "effort":{"level":false},
        "cost":{"total_cost_usd":0.3},
        "rate_limits":{"five_hour":{"used_percentage":20,"resets_at":false},"seven_day":{"used_percentage":"bad","resets_at":1796500000}},
    });
    let agy = json!({
        "session_id":"fixture", "model":{"id": false, "display_name":"Gemini", "effort":"medium"},
        "quota":{"gemini-5h":{"remaining_fraction":0.5,"reset_time":[]},"gemini-weekly":{"remaining_fraction":false,"reset_time":"2026-07-06T07:50:32Z"}},
    });
    for (is_agy, input, expected) in [
        (
            false,
            claude,
            json!({"kind":"claude","model":{"id":"claude-legacy"},"cost":{"total_cost_usd":0.3},"rate_limits":{"five_hour":{"used_percentage":20.0},"seven_day":{"resets_at":1796500000}}}),
        ),
        (
            true,
            agy,
            json!({"kind":"agy","session_id":"fixture","model":"Gemini","effort":"medium","quota":{"gemini-5h":{"remaining_fraction":0.5},"gemini-weekly":{"reset_time":"2026-07-06T07:50:32Z"}}}),
        ),
        (
            true,
            json!({"model":"agy-legacy"}),
            json!({"kind":"agy","model":"agy-legacy"}),
        ),
    ] {
        let fields = super::ingest::fields(is_agy, &input).unwrap();
        assert_eq!(serde_json::to_value(fields).unwrap(), expected);
    }
}
