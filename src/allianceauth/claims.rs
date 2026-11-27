//! Userinfo claims from Alliance Auth, mapped onto the account we keep.
//!
//! Only the fields named here are read. `access_token` and `refresh_token` show up
//! inside the `characters` claim of the Alliance Auth plugin and are ignored: an ESI
//! refresh token is not something this process stores. Tracking asks the token broker
//! for a short-lived access token instead.

use serde_json::{Map, Value};

use crate::config::AllianceAuthConfig;

/// One EVE character the Alliance Auth account may fly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AaCharacter {
    pub character_id: i64,
    pub name: String,
    pub owner_hash: Option<String>,
    pub corporation_id: Option<i64>,
    pub corporation_name: Option<String>,
    pub corporation_ticker: Option<String>,
    pub alliance_id: Option<i64>,
    pub alliance_name: Option<String>,
    pub alliance_ticker: Option<String>,
    pub scopes: Vec<String>,
}

/// The Alliance Auth account, after claims we do not keep have been dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AaProfile {
    /// OIDC `sub`: the Alliance Auth user id, stable for the life of that user row.
    pub user_id: String,
    /// Main character first.
    pub characters: Vec<AaCharacter>,
    pub groups: Vec<String>,
    pub state: Option<String>,
    /// Strings from the permission claim, when it was a list or a string.
    pub permissions: Vec<String>,
    /// The permission claim was the boolean `true`.
    pub permission_flag: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClaimError {
    #[error("userinfo was not an object")]
    NotAnObject,
    #[error("userinfo had no subject")]
    MissingSubject,
}

impl AaProfile {
    /// A login is allowed with the permission claim, or with a configured group or state.
    ///
    /// An empty group and state list does not mean everyone. `ALLOWED_AFFILIATION_IDS`
    /// is the EVE SSO rule and is not consulted here.
    pub fn admitted(&self, config: &AllianceAuthConfig) -> bool {
        let by_permission = self.permission_flag
            || self
                .permissions
                .iter()
                .any(|have| have == &config.permission);
        let by_group = config
            .allowed_groups
            .iter()
            .any(|want| self.groups.iter().any(|have| same_name(have, want)));
        let by_state = config.allowed_states.iter().any(|want| {
            self.state
                .as_deref()
                .is_some_and(|have| same_name(have, want))
        });
        by_permission || by_group || by_state
    }
}

pub(super) fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// Map a userinfo document. Unknown keys, including token material, are not copied.
pub fn parse(document: &Value, config: &AllianceAuthConfig) -> Result<AaProfile, ClaimError> {
    let claims = document.as_object().ok_or(ClaimError::NotAnObject)?;
    let user_id = claims
        .get("sub")
        .and_then(as_text)
        .filter(|s| !s.is_empty())
        .ok_or(ClaimError::MissingSubject)?;

    let mut characters = character_list(claims.get(&config.characters_claim));
    if let Some(main) = main_character(claims) {
        match characters
            .iter_mut()
            .find(|c| c.character_id == main.character_id)
        {
            Some(existing) => fill(existing, &main),
            None => characters.insert(0, main),
        }
    }
    // The main character leads, so a new account prefers it.
    if let Some(main_id) = claims.get("character_id").and_then(as_i64)
        && let Some(pos) = characters.iter().position(|c| c.character_id == main_id)
        && pos != 0
    {
        let main = characters.remove(pos);
        characters.insert(0, main);
    }

    let (permission_flag, permissions) = match claims.get(&config.permission_claim) {
        Some(value) => permission_claim(value, &config.permission),
        None => (false, Vec::new()),
    };

    Ok(AaProfile {
        user_id,
        characters,
        groups: names(claims.get(&config.groups_claim)),
        state: claims.get(&config.state_claim).and_then(one_name),
        permissions,
        permission_flag,
    })
}

fn main_character(claims: &Map<String, Value>) -> Option<AaCharacter> {
    let character_id = claims
        .get("character_id")
        .and_then(as_i64)
        .or_else(|| claims.get("eve_character_id").and_then(as_i64))?;
    Some(AaCharacter {
        character_id,
        name: character_name(
            claims.get("character_name").or_else(|| claims.get("name")),
            character_id,
        ),
        owner_hash: None,
        corporation_id: claims
            .get("corporation_id")
            .and_then(as_i64)
            .or_else(|| claims.get("eve_corporation_id").and_then(as_i64)),
        corporation_name: claims
            .get("corporation_name")
            .and_then(as_text)
            .or_else(|| claims.get("eve_corporation_name").and_then(as_text)),
        corporation_ticker: claims
            .get("corporation_ticker")
            .and_then(as_text)
            .or_else(|| claims.get("eve_corporation_ticker").and_then(as_text)),
        alliance_id: claims
            .get("alliance_id")
            .and_then(as_i64)
            .or_else(|| claims.get("eve_alliance_id").and_then(as_i64)),
        alliance_name: claims
            .get("alliance_name")
            .and_then(as_text)
            .or_else(|| claims.get("eve_alliance_name").and_then(as_text)),
        alliance_ticker: claims
            .get("alliance_ticker")
            .and_then(as_text)
            .or_else(|| claims.get("eve_alliance_ticker").and_then(as_text)),
        scopes: Vec::new(),
    })
}

fn character_list(value: Option<&Value>) -> Vec<AaCharacter> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut out: Vec<AaCharacter> = Vec::new();
    for item in items {
        let Some(character) = one_character(item) else {
            continue;
        };
        if let Some(existing) = out
            .iter_mut()
            .find(|c| c.character_id == character.character_id)
        {
            fill(existing, &character);
        } else {
            out.push(character);
        }
        if out.len() == 64 {
            break;
        }
    }
    out
}

/// Keys read from one character object. Token fields are not among them.
fn one_character(value: &Value) -> Option<AaCharacter> {
    let object = value.as_object()?;
    let character_id = object.get("character_id").and_then(as_i64)?;
    Some(AaCharacter {
        character_id,
        name: character_name(object.get("character_name"), character_id),
        owner_hash: object.get("character_owner_hash").and_then(as_text),
        corporation_id: object.get("corporation_id").and_then(as_i64),
        corporation_name: object.get("corporation_name").and_then(as_text),
        corporation_ticker: object.get("corporation_ticker").and_then(as_text),
        alliance_id: object.get("alliance_id").and_then(as_i64),
        alliance_name: object.get("alliance_name").and_then(as_text),
        alliance_ticker: object.get("alliance_ticker").and_then(as_text),
        scopes: names(object.get("scopes")),
    })
}

fn fill(into: &mut AaCharacter, extra: &AaCharacter) {
    if into.name.starts_with("Character ") {
        into.name.clone_from(&extra.name);
    }
    if into.owner_hash.is_none() {
        into.owner_hash.clone_from(&extra.owner_hash);
    }
    if into.corporation_id.is_none() {
        into.corporation_id = extra.corporation_id;
    }
    if into.corporation_name.is_none() {
        into.corporation_name.clone_from(&extra.corporation_name);
    }
    if into.corporation_ticker.is_none() {
        into.corporation_ticker
            .clone_from(&extra.corporation_ticker);
    }
    if into.alliance_id.is_none() {
        into.alliance_id = extra.alliance_id;
    }
    if into.alliance_name.is_none() {
        into.alliance_name.clone_from(&extra.alliance_name);
    }
    if into.alliance_ticker.is_none() {
        into.alliance_ticker.clone_from(&extra.alliance_ticker);
    }
    if into.scopes.is_empty() {
        into.scopes.clone_from(&extra.scopes);
    }
}

fn character_name(value: Option<&Value>, character_id: i64) -> String {
    value
        .and_then(as_text)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Character {character_id}"))
}

fn permission_claim(value: &Value, permission: &str) -> (bool, Vec<String>) {
    match value {
        Value::Bool(flag) => (*flag, Vec::new()),
        Value::String(text) => {
            let permissions = names(Some(&Value::Array(
                text.split([',', ' '])
                    .map(|part| Value::String(part.to_string()))
                    .collect(),
            )));
            let flag = permissions.iter().any(|have| have == permission);
            (flag, permissions)
        }
        Value::Array(_) => {
            let permissions = names(Some(value));
            let flag = permissions.iter().any(|have| have == permission);
            (flag, permissions)
        }
        _ => (false, Vec::new()),
    }
}

fn names(value: Option<&Value>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    let raw: Vec<String> = match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items.iter().filter_map(as_text).collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for name in raw {
        let trimmed = name.trim();
        if trimmed.is_empty() || out.iter().any(|have: &String| same_name(have, trimmed)) {
            continue;
        }
        out.push(trimmed.to_string());
        if out.len() == 256 {
            break;
        }
    }
    out
}

fn one_name(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Value::Array(items) => items.iter().find_map(as_text),
        _ => None,
    }
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().filter(|id| *id > 0),
        Value::String(text) => text.parse::<i64>().ok().filter(|id| *id > 0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AllianceAuthConfig, AllianceAuthEnv};

    fn config() -> AllianceAuthConfig {
        AllianceAuthConfig::parse(AllianceAuthEnv {
            base_url: Some("https://auth.example.com".into()),
            client_id: Some("client".into()),
            client_secret: Some("secret".into()),
            public_url: Some("http://localhost".into()),
            ..AllianceAuthEnv::default()
        })
        .unwrap()
        .unwrap()
    }

    fn with_groups(groups: &str, states: &str) -> AllianceAuthConfig {
        AllianceAuthConfig::parse(AllianceAuthEnv {
            base_url: Some("https://auth.example.com".into()),
            client_id: Some("client".into()),
            client_secret: Some("secret".into()),
            public_url: Some("http://localhost".into()),
            allowed_groups: Some(groups.into()),
            allowed_states: Some(states.into()),
            ..AllianceAuthEnv::default()
        })
        .unwrap()
        .unwrap()
    }

    #[test]
    fn maps_characters_groups_and_state_and_drops_token_material() {
        let secret = "esi-refresh-do-not-store";
        let access = "esi-access-do-not-store";
        let document = serde_json::json!({
            "sub": 42,
            "character_id": 1001,
            "character_name": "Main",
            "eve_corporation_id": 2001,
            "eve_corporation_name": "Corp",
            "eve_corporation_ticker": "CORP",
            "groups": ["Mappers", "Mappers", ""],
            "state": "Member",
            "permissions": ["wormholesystems.access_wormholesystems", "other.thing"],
            "characters": [{
                "character_id": 1002,
                "character_name": "Alt",
                "character_owner_hash": "hash-1",
                "corporation_id": 2002,
                "scopes": ["esi-location.read_online.v1"],
                "access_token": access,
                "refresh_token": secret
            }, {
                "character_id": 1001,
                "character_name": "Main",
                "refresh_token": secret,
                "scopes": ["publicData"]
            }]
        });
        let profile = parse(&document, &config()).unwrap();
        let rendered = format!("{profile:?}");
        assert!(!rendered.contains(secret), "{rendered}");
        assert!(!rendered.contains(access), "{rendered}");
        assert_eq!(profile.user_id, "42");
        assert_eq!(profile.characters[0].character_id, 1001);
        assert_eq!(profile.characters[0].corporation_id, Some(2001));
        assert_eq!(
            profile.characters[0].corporation_ticker.as_deref(),
            Some("CORP")
        );
        assert_eq!(profile.characters[0].scopes, vec!["publicData"]);
        assert_eq!(profile.characters[1].character_id, 1002);
        assert_eq!(profile.characters[1].owner_hash.as_deref(), Some("hash-1"));
        assert_eq!(profile.groups, vec!["Mappers"]);
        assert_eq!(profile.state.as_deref(), Some("Member"));
        assert!(profile.admitted(&config()));
    }

    #[test]
    fn permission_gate_accepts_a_boolean_claim_or_a_group_or_a_state() {
        let closed = config();
        let open = with_groups("Mappers", "Member");
        let no_perm = serde_json::json!({
            "sub": "7",
            "character_id": 1001,
            "character_name": "Main",
            "groups": ["Scouts"],
            "state": "Guest"
        });
        let profile = parse(&no_perm, &closed).unwrap();
        assert!(!profile.admitted(&closed));
        assert!(!profile.admitted(&open));

        let grouped = serde_json::json!({
            "sub": "7",
            "groups": ["mappers"],
            "character_id": 1001,
            "character_name": "Main"
        });
        assert!(parse(&grouped, &open).unwrap().admitted(&open));

        let stated = serde_json::json!({
            "sub": "7",
            "state": "member",
            "character_id": 1001,
            "character_name": "Main"
        });
        assert!(parse(&stated, &open).unwrap().admitted(&open));

        let mut boolean_config = closed;
        // The claim name is whatever the install points at. A boolean true is enough.
        boolean_config.permission_claim = "can_login".into();
        let flagged = serde_json::json!({
            "sub": "7",
            "can_login": true,
            "character_id": 1001,
            "character_name": "Main"
        });
        let profile = parse(&flagged, &boolean_config).unwrap();
        assert!(profile.permission_flag);
        assert!(profile.admitted(&boolean_config));
    }

    #[test]
    fn a_missing_subject_is_refused() {
        let document = serde_json::json!({"character_id": 1001});
        assert_eq!(parse(&document, &config()), Err(ClaimError::MissingSubject));
    }
}
