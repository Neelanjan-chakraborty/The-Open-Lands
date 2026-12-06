//! Kingdom policies: a small, typed registry of governance settings.
//!
//! Adding a policy means adding one entry here; storage, history, activation
//! delay and permissions are generic. Values are JSON so the set can grow
//! without schema changes.

use serde_json::{Value, json};

pub const WAR_DECLARATION: &str = "military.war_declaration";
pub const INVITATIONS: &str = "political.invitations";
pub const EXPANSION: &str = "territorial.expansion";
pub const OUTPOSTS_PER_MEMBER: &str = "territorial.outposts_per_member";

pub const KEYS: [&str; 4] = [WAR_DECLARATION, INVITATIONS, EXPANSION, OUTPOSTS_PER_MEMBER];

/// The value in force until a kingdom chooses otherwise.
#[must_use]
pub fn default_value(key: &str) -> Option<Value> {
    match key {
        WAR_DECLARATION | INVITATIONS => Some(json!("ruler")),
        EXPANSION => Some(json!("anyone")),
        OUTPOSTS_PER_MEMBER => Some(json!(2)),
        _ => None,
    }
}

/// Check that `value` is acceptable for `key`.
pub fn validate(key: &str, value: &Value) -> Result<(), &'static str> {
    match key {
        WAR_DECLARATION | INVITATIONS => match value.as_str() {
            Some("ruler" | "ruler_and_governors") => Ok(()),
            _ => Err("use \"ruler\" or \"ruler_and_governors\""),
        },
        EXPANSION => match value.as_str() {
            Some("anyone" | "governors") => Ok(()),
            _ => Err("use \"anyone\" or \"governors\""),
        },
        OUTPOSTS_PER_MEMBER => match value.as_i64() {
            Some(0..=5) => Ok(()),
            _ => Err("use a whole number from 0 to 5"),
        },
        _ => Err("unknown policy"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_a_valid_default() {
        for key in KEYS {
            let value = default_value(key).expect("default");
            assert_eq!(validate(key, &value), Ok(()), "{key}");
        }
        assert!(default_value("nonsense").is_none());
    }

    #[test]
    fn invalid_values_are_rejected() {
        assert!(validate(WAR_DECLARATION, &json!("everyone")).is_err());
        assert!(validate(EXPANSION, &json!(3)).is_err());
        assert!(validate(OUTPOSTS_PER_MEMBER, &json!(9)).is_err());
        assert!(validate(OUTPOSTS_PER_MEMBER, &json!("two")).is_err());
        assert!(validate("nonsense", &json!(1)).is_err());
    }
}
