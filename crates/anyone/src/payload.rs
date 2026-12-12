//! On-disk format shared with anyone-core. Only these fields can be serialized.

use serde::{Deserialize, Serialize};

pub(crate) const VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
pub(crate) struct Delivery {
    pub v: u32,
    pub at_ms: i64,
    #[serde(flatten)]
    pub fields: Fields,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Fields {
    Claude(Claude),
    Agy(Agy),
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Claude {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ClaudeModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<ClaudeEffort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<ClaudeCost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<ClaudeLimits>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ClaudeModel {
    pub id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum ClaudeEffort {
    Level { level: String },
    Text(String),
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ClaudeCost {
    pub total_cost_usd: f64,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ClaudeLimits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<ClaudeWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<ClaudeWindow>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ClaudeWindow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_percentage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Agy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<AgyQuota>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct AgyQuota {
    #[serde(rename = "gemini-5h", skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<AgyWindow>,
    #[serde(rename = "gemini-weekly", skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<AgyWindow>,
    #[serde(rename = "3p-5h", skip_serializing_if = "Option::is_none")]
    pub partner_five_hour: Option<AgyWindow>,
    #[serde(rename = "3p-weekly", skip_serializing_if = "Option::is_none")]
    pub partner_seven_day: Option<AgyWindow>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct AgyWindow {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<AgyReset>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum AgyReset {
    UnixSeconds(i64),
    Iso8601(String),
}
