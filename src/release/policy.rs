use crate::errors::AppError;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const UPDATE_POLICY_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_TTL_CAP_HOURS: u64 = 240;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorCode {
    Green,
    Orange,
    Red,
    RedSilent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PolicyMode {
    Immediate,
    Hold,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdatePolicy {
    pub schema_version: u32,
    pub release_tag: String,
    pub release_hash: String,
    pub color_code: ColorCode,
    pub policy_mode: PolicyMode,
    #[serde(default)]
    pub ttl_hours: u64,
    #[serde(deserialize_with = "deserialize_u64_from_string_or_number")]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyDecision {
    pub requires_hold: bool,
    pub effective_ttl_hours: u64,
    pub release_at_unix: u64,
}

#[derive(Debug, Clone)]
pub struct PolicyFileReader {
    path: PathBuf,
}

impl PolicyFileReader {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn read(&self) -> Result<UpdatePolicy, AppError> {
        read_policy_file(&self.path)
    }
}

pub fn read_policy_file(path: &Path) -> Result<UpdatePolicy, AppError> {
    let content = fs::read_to_string(path).map_err(|error| {
        AppError::Policy(format!(
            "failed to read update policy file `{}`: {}",
            path.display(),
            error
        ))
    })?;

    let policy: UpdatePolicy = serde_json::from_str(&content)
        .map_err(|error| AppError::Policy(format!("invalid update policy json: {error}")))?;
    validate_update_policy(&policy)?;
    Ok(policy)
}

pub fn validate_update_policy(policy: &UpdatePolicy) -> Result<(), AppError> {
    if policy.schema_version != UPDATE_POLICY_SCHEMA_VERSION {
        return Err(AppError::Policy(format!(
            "unsupported update policy schema_version {}, expected {}",
            policy.schema_version, UPDATE_POLICY_SCHEMA_VERSION
        )));
    }
    if policy.release_tag.trim().is_empty() {
        return Err(AppError::Policy(
            "update policy field `release_tag` cannot be empty".to_string(),
        ));
    }
    if policy.release_hash.trim().is_empty() {
        return Err(AppError::Policy(
            "update policy field `release_hash` cannot be empty".to_string(),
        ));
    }
    if !policy
        .release_hash
        .trim()
        .chars()
        .all(|character| character.is_ascii_hexdigit())
    {
        return Err(AppError::Policy(
            "update policy field `release_hash` must be hex".to_string(),
        ));
    }
    if policy.updated_at == 0 {
        return Err(AppError::Policy(
            "update policy field `updated_at` must be greater than zero".to_string(),
        ));
    }

    Ok(())
}

pub fn evaluate_wait_policy(
    policy: &UpdatePolicy,
    ttl_cap_hours: u64,
) -> Result<PolicyDecision, AppError> {
    let cap = ttl_cap_hours.max(1);
    let detected_at = policy.updated_at;

    let (requires_hold, default_ttl_hours) = match policy.color_code {
        ColorCode::Green => (false, 0),
        ColorCode::Orange => (policy.policy_mode == PolicyMode::Hold, 24),
        ColorCode::Red => (policy.policy_mode == PolicyMode::Hold, 48),
        ColorCode::RedSilent => (true, 72),
    };

    let effective_ttl_hours = if requires_hold {
        let requested = policy.ttl_hours;
        let with_default = requested.max(default_ttl_hours);
        with_default.min(cap)
    } else {
        0
    };

    let release_delta_secs = effective_ttl_hours.checked_mul(60 * 60).ok_or_else(|| {
        AppError::Policy("ttl overflow while converting hours to seconds".to_string())
    })?;
    let release_at_unix = detected_at
        .checked_add(release_delta_secs)
        .ok_or_else(|| AppError::Policy("release_at_unix overflow".to_string()))?;

    Ok(PolicyDecision {
        requires_hold,
        effective_ttl_hours,
        release_at_unix,
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum StringOrU64 {
    String(String),
    U64(u64),
}

fn deserialize_u64_from_string_or_number<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    match StringOrU64::deserialize(deserializer)? {
        StringOrU64::U64(value) => Ok(value),
        StringOrU64::String(value) => value.trim().parse::<u64>().map_err(|error| {
            D::Error::custom(format!("invalid integer string `{value}`: {error}"))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{ColorCode, PolicyMode, UpdatePolicy, evaluate_wait_policy};

    fn policy(color_code: ColorCode, policy_mode: PolicyMode, ttl_hours: u64) -> UpdatePolicy {
        UpdatePolicy {
            schema_version: 1,
            release_tag: "v1.2.3".to_string(),
            release_hash: "0a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string(),
            color_code,
            policy_mode,
            ttl_hours,
            updated_at: 1_774_855_499,
        }
    }

    #[test]
    fn green_is_always_immediate() {
        let decision = evaluate_wait_policy(&policy(ColorCode::Green, PolicyMode::Hold, 999), 240)
            .expect("green policy should evaluate");
        assert!(!decision.requires_hold);
        assert_eq!(decision.effective_ttl_hours, 0);
        assert_eq!(decision.release_at_unix, 1_774_855_499);
    }

    #[test]
    fn red_silent_is_always_hold_and_uses_default_floor() {
        let decision =
            evaluate_wait_policy(&policy(ColorCode::RedSilent, PolicyMode::Immediate, 1), 240)
                .expect("red_silent policy should evaluate");
        assert!(decision.requires_hold);
        assert_eq!(decision.effective_ttl_hours, 72);
    }

    #[test]
    fn ttl_is_capped_by_cap() {
        let decision = evaluate_wait_policy(&policy(ColorCode::Red, PolicyMode::Hold, 999), 240)
            .expect("red policy should evaluate");
        assert_eq!(decision.effective_ttl_hours, 240);
    }
}
