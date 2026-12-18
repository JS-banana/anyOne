use super::*;

#[test]
fn codex_quota_windows_are_classified_by_duration_even_on_quota_only_rows() {
    use crate::store::quotas::Window;
    let mut usage = Usage::default();
    usage.observe(AgentKind::Codex, br#"{"type":"event_msg","timestamp":"2026-12-06T00:00:00.120Z","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":null,"primary":{"used_percent":21.5,"window_minutes":10080,"resets_at":null},"secondary":{"used_percent":6.5,"window_minutes":300,"resets_at":1796515200}}}}"#, true);
    let five = usage.quotas[Window::FiveHours as usize].unwrap();
    let seven = usage.quotas[Window::SevenDays as usize].unwrap();
    assert_eq!(
        (five.used_percent, five.resets_at_ms),
        (Some(6.5), Some(1_796_515_200_000))
    );
    assert_eq!((seven.used_percent, seven.resets_at_ms), (Some(21.5), None));
    assert_eq!(five.observed_at_ms, 1_796_515_200_120);
    usage.observe(AgentKind::Codex, br#"{"type":"event_msg","timestamp":"2026-12-05T23:00:00Z","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":51,"window_minutes":10080},"secondary":null}}}"#, true);
    usage.observe(AgentKind::Codex, br#"{"type":"event_msg","timestamp":"2026-12-06T01:00:00Z","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":51,"window_minutes":60},"secondary":null}}}"#, true);
    assert_eq!(usage.quotas, [Some(five), Some(seven)]);
    assert_eq!(usage.tokens, Tokens::default());
    usage.observe(AgentKind::Codex, br#"{"type":"event_msg","timestamp":"2026-12-06T01:00:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"output_tokens":400},"total_token_usage":{"output_tokens":500}},"rate_limits":null}}"#, true);
    assert_eq!(usage.tokens.output, 500);
}

#[test]
fn codex_uses_default_or_legacy_quota_pool_when_pools_interleave() {
    use crate::store::quotas::Window;
    let mut usage = Usage::default();
    for (minute, id, used, expected) in [
        ("00", "", 11, 11.0),
        ("01", r#""limit_id":"codex_spark","#, 80, 11.0),
        ("02", r#""limit_id":"codex","#, 13, 13.0),
        ("03", r#""limit_id":"codex_spark","#, 91, 13.0),
        ("04", r#""limit_id":42,"#, 92, 13.0),
        ("05", r#""limit_id":null,"#, 14, 14.0),
        ("06", "", 15, 15.0),
    ] {
        let line = format!(
            r#"{{"type":"event_msg","timestamp":"2026-12-06T00:{minute}:00Z","payload":{{"type":"token_count","info":{{"last_token_usage":{{"output_tokens":1}},"total_token_usage":{{"output_tokens":{used}}}}},"rate_limits":{{{id}"primary":{{"used_percent":{used},"window_minutes":300}}}}}}}}"#
        );
        usage.observe(AgentKind::Codex, line.as_bytes(), true);
        assert_eq!(
            usage.quotas[Window::FiveHours as usize]
                .unwrap()
                .used_percent,
            Some(expected)
        );
        assert_eq!(usage.tokens.output, used);
    }
}

fn read(usage: &mut Usage, kind: AgentKind, lines: &str) {
    for line in lines.lines() {
        usage.observe(kind, line.as_bytes(), true);
    }
}

#[test]
fn claude_counts_message_ids_and_times_the_last_block_and_legacy_parent() {
    let mut usage = Usage::default();
    read(
        &mut usage,
        AgentKind::Claude,
        r#"
{"type":"api-request","id":"req","timestamp":"2026-12-05T00:00:00.200Z"}
{"type":"assistant","requestRef":"req","timestamp":"2026-12-05T00:00:04.200Z","message":{"id":"msg","model":"opus","usage":{"input_tokens":7,"cache_read_input_tokens":13,"cache_creation_input_tokens":17,"output_tokens":400,"output_tokens_details":{"thinking_tokens":19}}}}
{"type":"assistant","requestRef":"req","timestamp":"2026-12-05T00:00:08.200Z","message":{"id":"msg","model":"opus","usage":{"input_tokens":7,"cache_read_input_tokens":13,"cache_creation_input_tokens":17,"output_tokens":400}}}
{"type":"assistant","message":{"id":"fake","model":"<synthetic>","usage":{"output_tokens":9000}}}
{"type":"cost-state","message":{"model":"bogus","usage":{"output_tokens":9000}}}
{"type":"assistant","message":
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(7, 13, 17, 400, 19));
    assert_eq!(usage.context, 37);
    assert_eq!(usage.model.as_deref(), Some("opus"));
    assert_eq!(usage.rate(), 50.0);
    read(
        &mut usage,
        AgentKind::Claude,
        r#"
{"type":"user","uuid":"human","timestamp":"2026-12-04T18:00:09-06:00","message":{"content":[{"text":"private"}]}}
{"type":"assistant","parentUuid":"human","timestamp":"2026-12-05T00:00:11Z","message":{"id":"next","model":"fable","usage":{"input_tokens":81,"output_tokens":600}}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(88, 13, 17, 1000, 19));
    assert_eq!(usage.context, 81);
    assert_eq!(usage.model.as_deref(), Some("fable"));
    assert_eq!(usage.rate(), 100.0);
}

#[test]
fn claude_subagents_contribute_tokens_alone_and_ids_and_anchors_are_bounded() {
    let mut usage = Usage::default();
    for id in 0..80 {
        let start = format!(
            r#"{{"type":"api-request","id":"req{id}","timestamp":"2026-12-05T00:00:00Z"}}"#
        );
        usage.observe(AgentKind::Claude, start.as_bytes(), true);
        let response = format!(
            r#"{{"type":"assistant","message":{{"id":"msg{id}","model":"opus","usage":{{"output_tokens":400}}}}}}"#
        );
        usage.observe(AgentKind::Claude, response.as_bytes(), false);
    }
    assert_eq!(usage.claude.anchors.len(), 64);
    assert_eq!(usage.claude.responses.len(), 64);
    assert_eq!(usage.tokens.output, 32000);
    assert_eq!(usage.context, 0);
    assert_eq!(usage.model, None);
    assert_eq!(usage.rate(), 0.0);
}

#[test]
fn codex_uses_cumulative_usage_and_one_precisely_timed_sample() {
    let mut usage = Usage::default();
    read(
        &mut usage,
        AgentKind::Codex,
        r#"
{"type":"turn_context","timestamp":"2026-12-05T00:00:00Z","payload":{"model":"first"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:01Z","payload":{"type":"function_call_output"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:02Z","payload":{"type":"reasoning"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:03Z","payload":{"type":"message","role":"assistant"}}
{"type":"token_usage_record","timestamp":"2026-12-05T00:00:05Z","payload":{"model":"ignored","usage":{"input_tokens":50,"cached_input_tokens":10,"cache_write_input_tokens":6,"output_tokens":600,"reasoning_output_tokens":40}}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:06Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":50,"cached_input_tokens":10,"cache_write_input_tokens":6,"output_tokens":600,"reasoning_output_tokens":40},"total_token_usage":{"input_tokens":180,"cached_input_tokens":32,"cache_write_input_tokens":10,"output_tokens":2010,"reasoning_output_tokens":200}}}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:08Z","payload":{"type":"token_count","info":{"last_token_usage":{},"total_token_usage":{"output_tokens":9000}}}}
{"type":"turn_context","payload":{"model":"second"}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(148, 32, 10, 2010, 200));
    assert_eq!(usage.context, 56);
    assert_eq!(usage.model.as_deref(), Some("second"));
    assert_eq!(usage.model_at_ms, None);
    assert_eq!(usage.rate(), 150.0);
    assert_eq!(usage.speed.samples.len(), 1);
    read(
        &mut usage,
        AgentKind::Codex,
        r#"
{"type":"token_usage_record","payload":{"usage":{"input_tokens":90,"output_tokens":40},"thread_token_usage":{"input_tokens":270,"cached_input_tokens":32,"output_tokens":2050}}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(238, 32, 0, 2050, 0));
    assert_eq!(usage.context, 90);
}

#[test]
fn older_codex_uses_token_count_as_response_end() {
    let mut usage = Usage::default();
    read(
        &mut usage,
        AgentKind::Codex,
        r#"
{"type":"event_msg","timestamp":"2026-12-05T00:00:00Z","payload":{"type":"task_started"}}
{"type":"response_item","timestamp":"2026-12-05T00:00:02Z","payload":{"type":"custom_tool_call"}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:08Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":10,"output_tokens":800},"total_token_usage":{"input_tokens":40,"output_tokens":1400}}}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(40, 0, 0, 1400, 0));
    assert_eq!(usage.context, 10);
    assert_eq!(usage.rate(), 100.0);
}

#[test]
fn pi_and_agy_count_only_valid_responses_and_use_vendor_timings() {
    // pi dedupes response ids including nonadjacent and uses both timings
    let pi = r#"
{"type":"message","message":{"role":"assistant","model":"first","responseId":"r","durationMs":4000,"usage":{"input":5,"cacheRead":7,"cacheWrite":9,"output":400,"reasoning":100}}}
{"type":"message","timestamp":"1970-01-01T00:00:11Z","message":{"role":"assistant","model":"second","responseId":null,"timestamp":9000,"usage":{"input":2,"output":800}}}
{"type":"message","message":{"role":"assistant","model":"second","responseId":"r","durationMs":1,"usage":{"output":5000}}}
{"type":"message","message":{"role":"assistant","responseId":null,"durationMs":1,"usage":{"input":14,"output":199}}}
{"type":"model_change","message":{"role":"assistant","model":"ignored","usage":{"output":9000}}}
"#;
    // agy uses monotonic steps next step seconds and ignores errors
    let agy = r#"
{"type":"PLANNER_RESPONSE","step_index":5,"status":"DONE","created_at":"2026-12-05T00:00:00Z","model":"neon","input_tokens":21,"cache_read_tokens":18,"output_tokens":600,"tool_calls":[{"body":"private"}]}
{"type":"PLANNER_RESPONSE","step_index":3,"created_at":"2026-12-05T00:00:02Z","output_tokens":9000}
{"type":"GENERIC","step_index":6,"created_at":"2026-12-05T00:00:03Z"}
{"type":"PLANNER_RESPONSE","step_index":7,"status":"ERROR","model":"ignored","output_tokens":262144}
{"type":"PLANNER_RESPONSE","step_index":8,"status":"DONE","model":"carbon","input_tokens":60,"output_tokens":900,"created_at":"2026-12-05T00:00:10Z","tool_calls":[]}
{"type":"GENERIC","step_index":9,"created_at":"2026-12-05T00:00:11Z"}
"#;
    for (kind, records, tokens, context, model) in [
        (
            AgentKind::Pi,
            pi,
            Tokens::new(21, 7, 9, 1399, 100),
            14,
            "second",
        ),
        (
            AgentKind::Agy,
            agy,
            Tokens::new(81, 18, 0, 1500, 0),
            60,
            "carbon",
        ),
    ] {
        let mut usage = Usage::default();
        read(&mut usage, kind, records);
        assert_eq!(usage.tokens, tokens, "{kind:?}");
        assert_eq!(usage.context, context, "{kind:?}");
        assert_eq!(usage.model.as_deref(), Some(model), "{kind:?}");
        assert_eq!(usage.rate(), 200.0, "{kind:?}");
    }
}

#[test]
fn speed_keeps_five_positive_duration_samples_and_weights_by_time() {
    let mut speed = Speed::default();
    speed.add(1000, Some(1));
    for i in 1..=5 {
        speed.add(200, Some(i * 1000));
    }
    speed.add(199, Some(1));
    speed.add(10000, Some(0));
    speed.add(10000, Some(-100));
    assert_eq!(speed.samples.len(), 5);
    assert!((speed.rate() - (1000.0 / 15.0)).abs() < 0.00001);
}

#[test]
fn codex_zero_count_is_a_timing_anchor_without_replacing_metrics() {
    let mut usage = Usage::default();
    read(
        &mut usage,
        AgentKind::Codex,
        r#"
{"type":"turn_context","timestamp":"2026-12-05T00:00:00Z","payload":{"model":"first"}}
{"type":"response_item","payload":{"type":"message","role":"assistant"}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":10,"output_tokens":400}}}
{"type":"event_msg","timestamp":"2026-12-05T00:00:04Z","payload":{"type":"token_count","info":{"last_token_usage":{},"total_token_usage":{"output_tokens":9000}}}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(10, 0, 0, 400, 0));
    assert_eq!(usage.context, 10);
    assert_eq!(usage.rate(), 0.0);
    read(
        &mut usage,
        AgentKind::Codex,
        r#"
{"type":"response_item","timestamp":"2026-12-05T00:00:05Z","payload":{"type":"reasoning"}}
{"type":"token_usage_record","timestamp":"2026-12-05T00:00:06Z","payload":{"usage":{"input_tokens":20,"output_tokens":600}}}
"#,
    );
    assert_eq!(usage.tokens, Tokens::new(30, 0, 0, 1000, 0));
    assert_eq!(usage.context, 20);
    assert_eq!(usage.rate(), 300.0);
}

#[test]
fn pi_retains_only_the_most_recent_sixty_four_response_ids() {
    let mut usage = Usage::default();
    let response = |id| {
        format!(
            r#"{{"type":"message","message":{{"role":"assistant","responseId":"{id}","usage":{{"output":200}}}}}}"#
        )
    };
    for id in 0..65 {
        read(&mut usage, AgentKind::Pi, &response(id));
    }
    assert_eq!(usage.pi_ids.len(), 64);
    assert_eq!(usage.key().as_deref(), Some("64"));
    read(&mut usage, AgentKind::Pi, &response(1));
    assert_eq!(usage.tokens.output, 65 * 200);
    read(&mut usage, AgentKind::Pi, &response(0));
    assert_eq!(usage.tokens.output, 66 * 200);
}
