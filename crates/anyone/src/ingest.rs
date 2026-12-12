//! Select and type-check vendor fields before constructing a delivery.

use super::payload::{
    Agy, AgyQuota, AgyReset, AgyWindow, Claude, ClaudeCost, ClaudeEffort, ClaudeLimits,
    ClaudeModel, ClaudeWindow, Fields,
};
use serde_json::Value;

pub(crate) fn fields(agy: bool, input: &Value) -> Option<Fields> {
    let input = input.as_object()?;
    let session_id = text(input.get("session_id"));
    let model = input.get("model").unwrap_or(&Value::Null);
    if agy {
        let quota = input.get("quota").and_then(|quota| {
            let five_hour = quota.get("gemini-5h").and_then(agy_window);
            let seven_day = quota.get("gemini-weekly").and_then(agy_window);
            let partner_five_hour = quota.get("3p-5h").and_then(agy_window);
            let partner_seven_day = quota.get("3p-weekly").and_then(agy_window);
            (five_hour.is_some()
                || seven_day.is_some()
                || partner_five_hour.is_some()
                || partner_seven_day.is_some())
            .then_some(AgyQuota {
                five_hour,
                seven_day,
                partner_five_hour,
                partner_seven_day,
            })
        });
        Some(Fields::Agy(Agy {
            session_id,
            model: text(Some(model))
                .or_else(|| text(model.get("id")))
                .or_else(|| text(model.get("display_name"))),
            effort: text(model.get("effort")),
            quota,
        }))
    } else {
        let rate_limits = input.get("rate_limits").and_then(|limits| {
            let five_hour = limits.get("five_hour").and_then(claude_window);
            let seven_day = limits.get("seven_day").and_then(claude_window);
            (five_hour.is_some() || seven_day.is_some()).then_some(ClaudeLimits {
                five_hour,
                seven_day,
            })
        });
        let effort = input.get("effort").and_then(|effort| {
            text(effort.get("level"))
                .map(|level| ClaudeEffort::Level { level })
                .or_else(|| text(Some(effort)).map(ClaudeEffort::Text))
        });
        let cost = input
            .get("cost")
            .and_then(|cost| cost.get("total_cost_usd")?.as_f64())
            .map(|total_cost_usd| ClaudeCost { total_cost_usd });
        Some(Fields::Claude(Claude {
            session_id,
            model: text(Some(model))
                .or_else(|| text(model.get("id")))
                .map(|id| ClaudeModel { id }),
            effort,
            cost,
            rate_limits,
        }))
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value?
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn claude_window(window: &Value) -> Option<ClaudeWindow> {
    let used_percentage = window.get("used_percentage").and_then(Value::as_f64);
    let resets_at = window.get("resets_at").and_then(Value::as_i64);
    (used_percentage.is_some() || resets_at.is_some()).then_some(ClaudeWindow {
        used_percentage,
        resets_at,
    })
}

fn agy_window(window: &Value) -> Option<AgyWindow> {
    match window.get("disabled") {
        Some(Value::Bool(true)) => {
            return Some(AgyWindow {
                disabled: true,
                remaining_fraction: None,
                reset_time: None,
            });
        }
        None | Some(Value::Bool(false)) => {}
        _ => return None,
    }
    let remaining_fraction = window.get("remaining_fraction").and_then(Value::as_f64);
    let reset_time = window.get("reset_time").and_then(|value| {
        value
            .as_i64()
            .map(AgyReset::UnixSeconds)
            .or_else(|| text(Some(value)).map(AgyReset::Iso8601))
    });
    (remaining_fraction.is_some() || reset_time.is_some()).then_some(AgyWindow {
        disabled: false,
        remaining_fraction,
        reset_time,
    })
}
