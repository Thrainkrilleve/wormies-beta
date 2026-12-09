//! Alliance Auth, read from the environment only when an install opts into it.
//!
//! All three of `AA_BASE_URL`, `AA_CLIENT_ID` and `AA_CLIENT_SECRET` switch the
//! sign-in provider. Anything less is a mistake, not a hint to keep using EVE SSO:
//! a half-set install would look open while the operator thought it was gated.

use std::time::Duration;

use serde::Serialize;
use ts_rs::TS;

use super::{ConfigError, nonempty, public_url};

const DEFAULT_PERMISSION: &str = "wormholesystems.access_wormholesystems";
const DEFAULT_PERMISSION_CLAIM: &str = "permissions";
const DEFAULT_GROUPS_CLAIM: &str = "groups";
const DEFAULT_STATE_CLAIM: &str = "state";
const DEFAULT_CHARACTERS_CLAIM: &str = "characters";
const DEFAULT_SCOPES: &str = "openid profile email";
const DEFAULT_REFRESH_SECS: u64 = 60 * 60;

/// Which provider signs pilots in. EVE SSO unless Alliance Auth is fully configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AuthProviderKind {
    EveSso,
    /// Wire value `allianceauth`, not `alliance_auth`: that is the name the routes use.
    #[serde(rename = "allianceauth")]
    AllianceAuth,
}

/// What [`parse`] needs. Absent fields are the defaults; absent credentials mean EVE SSO.
#[derive(Debug, Clone, Default)]
pub struct AllianceAuthEnv {
    pub base_url: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub public_url: Option<String>,
    pub permission: Option<String>,
    pub permission_claim: Option<String>,
    pub groups_claim: Option<String>,
    pub state_claim: Option<String>,
    pub characters_claim: Option<String>,
    pub allowed_groups: Option<String>,
    pub allowed_states: Option<String>,
    pub map_creator_group: Option<String>,
    pub scopes: Option<String>,
    pub membership_refresh_secs: Option<String>,
    /// Another OIDC provider's discovery document, such as Sovrel's
    /// `{issuer}/.well-known/openid-configuration`. Default: Alliance Auth's.
    pub discovery_url: Option<String>,
    /// Where ESI access tokens are borrowed, such as Sovrel's `{issuer}/ext/v1/esi-token`.
    /// Default: the `allianceauth-wormholesystems` plugin's.
    pub token_broker_url: Option<String>,
}

/// A confidential Alliance Auth OIDC client. The secret stays out of `Debug`.
#[derive(Clone)]
pub struct AllianceAuthConfig {
    pub base_url: String,
    pub client_id: String,
    pub client_secret: String,
    /// The provider's discovery document. `AA_DISCOVERY_URL`, or Alliance Auth's
    /// `{AA_BASE_URL}/o/.well-known/openid-configuration`.
    pub discovery_url: String,
    /// `POST` here with the client's credentials and `{"character_id": …}` to borrow an ESI
    /// access token. `AA_TOKEN_BROKER_URL`, or the plugin's
    /// `{AA_BASE_URL}/wormholesystems/api/character-token/`.
    pub token_broker_url: String,
    /// `{WS_PUBLIC_URL}/auth/allianceauth/callback`.
    pub redirect_uri: String,
    pub scopes: String,
    /// Permission that admits a login, matched against [`Self::permission_claim`].
    pub permission: String,
    pub permission_claim: String,
    pub groups_claim: String,
    pub state_claim: String,
    pub characters_claim: String,
    /// Extra ways in, beside the permission claim. Empty does not mean everyone.
    pub allowed_groups: Vec<String>,
    pub allowed_states: Vec<String>,
    /// When set, membership of this group may create maps.
    pub map_creator_group: Option<String>,
    /// How often group and state membership is read again. At least a minute.
    pub membership_refresh: Duration,
    /// Whether "Sign in with EVE Online" is offered beside Alliance Auth, as on the
    /// Laravel build with `ALLIANCEAUTH_ONLY=false`. Pilots outside Alliance Auth sign in
    /// with EVE SSO, and their ESI tokens are kept here instead of borrowed from Alliance
    /// Auth. Set from `ALLIANCEAUTH_ONLY` and the `EVE_*` credentials.
    pub eve_sso: bool,
}

impl std::fmt::Debug for AllianceAuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AllianceAuthConfig")
            .field("base_url", &self.base_url)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("discovery_url", &self.discovery_url)
            .field("token_broker_url", &self.token_broker_url)
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .field("permission", &self.permission)
            .field("permission_claim", &self.permission_claim)
            .field("groups_claim", &self.groups_claim)
            .field("state_claim", &self.state_claim)
            .field("characters_claim", &self.characters_claim)
            .field("allowed_groups", &self.allowed_groups)
            .field("allowed_states", &self.allowed_states)
            .field("map_creator_group", &self.map_creator_group)
            .field("membership_refresh", &self.membership_refresh)
            .field("eve_sso", &self.eve_sso)
            .finish()
    }
}

impl AllianceAuthConfig {
    /// `None` when nothing Alliance Auth-related is set. An error when it is only partly set.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        Self::parse(AllianceAuthEnv {
            base_url: nonempty("AA_BASE_URL"),
            client_id: nonempty("AA_CLIENT_ID"),
            client_secret: nonempty("AA_CLIENT_SECRET"),
            public_url: nonempty("WS_PUBLIC_URL"),
            permission: nonempty("AA_PERMISSION"),
            permission_claim: nonempty("AA_PERMISSION_CLAIM"),
            groups_claim: nonempty("AA_GROUPS_CLAIM"),
            state_claim: nonempty("AA_STATE_CLAIM"),
            characters_claim: nonempty("AA_CHARACTERS_CLAIM"),
            allowed_groups: nonempty("AA_ALLOWED_GROUPS"),
            allowed_states: nonempty("AA_ALLOWED_STATES"),
            map_creator_group: nonempty("AA_MAP_CREATOR_GROUP"),
            scopes: nonempty("AA_SCOPES"),
            membership_refresh_secs: nonempty("AA_MEMBERSHIP_REFRESH_SECS"),
            discovery_url: nonempty("AA_DISCOVERY_URL"),
            token_broker_url: nonempty("AA_TOKEN_BROKER_URL"),
        })
    }

    pub fn parse(env: AllianceAuthEnv) -> Result<Option<Self>, ConfigError> {
        let credentials = [&env.base_url, &env.client_id, &env.client_secret];
        let any_credential = credentials.iter().any(|v| v.is_some());
        let any_other = env.permission.is_some()
            || env.permission_claim.is_some()
            || env.groups_claim.is_some()
            || env.state_claim.is_some()
            || env.characters_claim.is_some()
            || env.allowed_groups.is_some()
            || env.allowed_states.is_some()
            || env.map_creator_group.is_some()
            || env.scopes.is_some()
            || env.membership_refresh_secs.is_some()
            || env.discovery_url.is_some()
            || env.token_broker_url.is_some();
        if !any_credential && !any_other {
            return Ok(None);
        }
        let base_url = env.base_url.ok_or(ConfigError::Missing("AA_BASE_URL"))?;
        let client_id = env.client_id.ok_or(ConfigError::Missing("AA_CLIENT_ID"))?;
        let client_secret = env
            .client_secret
            .ok_or(ConfigError::Missing("AA_CLIENT_SECRET"))?;
        let public = env
            .public_url
            .ok_or(ConfigError::Missing("WS_PUBLIC_URL"))?;
        let public = public_url(Some(&public), &public)?;
        let base_url = normalize_base(&base_url)?;
        let discovery_url = match env.discovery_url {
            Some(url) => endpoint_url("AA_DISCOVERY_URL", &url)?,
            None => format!("{base_url}/o/.well-known/openid-configuration"),
        };
        let token_broker_url = match env.token_broker_url {
            Some(url) => endpoint_url("AA_TOKEN_BROKER_URL", &url)?,
            None => format!("{base_url}/wormholesystems/api/character-token/"),
        };

        Ok(Some(Self {
            discovery_url,
            token_broker_url,
            redirect_uri: format!("{public}/auth/allianceauth/callback"),
            base_url,
            client_id,
            client_secret,
            scopes: env.scopes.unwrap_or_else(|| DEFAULT_SCOPES.to_string()),
            permission: env
                .permission
                .unwrap_or_else(|| DEFAULT_PERMISSION.to_string()),
            permission_claim: claim_name(
                "AA_PERMISSION_CLAIM",
                env.permission_claim,
                DEFAULT_PERMISSION_CLAIM,
            )?,
            groups_claim: claim_name("AA_GROUPS_CLAIM", env.groups_claim, DEFAULT_GROUPS_CLAIM)?,
            state_claim: claim_name("AA_STATE_CLAIM", env.state_claim, DEFAULT_STATE_CLAIM)?,
            characters_claim: claim_name(
                "AA_CHARACTERS_CLAIM",
                env.characters_claim,
                DEFAULT_CHARACTERS_CLAIM,
            )?,
            allowed_groups: csv(env.allowed_groups.as_deref().unwrap_or("")),
            allowed_states: csv(env.allowed_states.as_deref().unwrap_or("")),
            map_creator_group: env.map_creator_group.and_then(|name| {
                let name = name.trim().to_string();
                (!name.is_empty()).then_some(name)
            }),
            membership_refresh: refresh_interval(env.membership_refresh_secs.as_deref())?,
            eve_sso: false,
        }))
    }

    pub fn kind(&self) -> AuthProviderKind {
        AuthProviderKind::AllianceAuth
    }

    /// The origin pilots open, without the callback path.
    pub fn public_url(&self) -> &str {
        self.redirect_uri
            .strip_suffix("/auth/allianceauth/callback")
            .unwrap_or(&self.redirect_uri)
    }
}

/// An absolute http(s) URL, kept as written apart from surrounding spaces.
fn endpoint_url(name: &'static str, raw: &str) -> Result<String, ConfigError> {
    let raw = raw.trim();
    let url =
        reqwest::Url::parse(raw).map_err(|err| ConfigError::Invalid(name, err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err(ConfigError::Invalid(
            name,
            "must be an absolute http or https URL".into(),
        ));
    }
    Ok(raw.to_string())
}

fn normalize_base(raw: &str) -> Result<String, ConfigError> {
    let url = reqwest::Url::parse(raw.trim())
        .map_err(|err| ConfigError::Invalid("AA_BASE_URL", err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err(ConfigError::Invalid(
            "AA_BASE_URL",
            "not an http(s) address".into(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ConfigError::Invalid(
            "AA_BASE_URL",
            "credentials do not belong in the url".into(),
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn claim_name(
    key: &'static str,
    value: Option<String>,
    default: &str,
) -> Result<String, ConfigError> {
    let name = value.unwrap_or_else(|| default.to_string());
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if ok {
        Ok(name)
    } else {
        Err(ConfigError::Invalid(
            key,
            format!("{name:?} is not a claim name"),
        ))
    }
}

fn csv(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let folded = entry.to_lowercase();
        if out
            .iter()
            .any(|have: &String| have.to_lowercase() == folded)
        {
            continue;
        }
        out.push(entry.to_string());
    }
    out
}

fn refresh_interval(value: Option<&str>) -> Result<Duration, ConfigError> {
    let Some(value) = value else {
        return Ok(Duration::from_secs(DEFAULT_REFRESH_SECS));
    };
    let secs: u64 = value.parse().map_err(|_| {
        ConfigError::Invalid(
            "AA_MEMBERSHIP_REFRESH_SECS",
            format!("{value:?} is not a number of seconds"),
        )
    })?;
    Ok(Duration::from_secs(secs.max(60)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds() -> AllianceAuthEnv {
        AllianceAuthEnv {
            base_url: Some("https://auth.example.com/".into()),
            client_id: Some("client".into()),
            client_secret: Some("top-secret-value".into()),
            public_url: Some("https://map.example.com".into()),
            ..AllianceAuthEnv::default()
        }
    }

    #[test]
    fn endpoints_default_to_alliance_auth_and_can_point_at_sovrel() {
        let aa = AllianceAuthConfig::parse(creds()).unwrap().unwrap();
        assert_eq!(
            aa.discovery_url,
            "https://auth.example.com/o/.well-known/openid-configuration"
        );
        assert_eq!(
            aa.token_broker_url,
            "https://auth.example.com/wormholesystems/api/character-token/"
        );
        let sovrel = AllianceAuthConfig::parse(AllianceAuthEnv {
            discovery_url: Some(
                " https://sovrel.example.com/.well-known/openid-configuration ".into(),
            ),
            token_broker_url: Some("https://sovrel.example.com/ext/v1/esi-token".into()),
            ..creds()
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            sovrel.discovery_url,
            "https://sovrel.example.com/.well-known/openid-configuration"
        );
        assert_eq!(
            sovrel.token_broker_url,
            "https://sovrel.example.com/ext/v1/esi-token"
        );
        let bad = AllianceAuthConfig::parse(AllianceAuthEnv {
            token_broker_url: Some("ftp://sovrel.example.com/x".into()),
            ..creds()
        });
        assert!(matches!(
            bad,
            Err(ConfigError::Invalid("AA_TOKEN_BROKER_URL", _))
        ));
    }

    #[test]
    fn nothing_set_stays_on_eve_sso() {
        let parsed = AllianceAuthConfig::parse(AllianceAuthEnv::default()).unwrap();
        assert!(parsed.is_none());
    }

    #[test]
    fn all_three_credentials_select_alliance_auth() {
        let parsed = AllianceAuthConfig::parse(creds()).unwrap().unwrap();
        assert_eq!(parsed.kind(), AuthProviderKind::AllianceAuth);
        assert_eq!(parsed.base_url, "https://auth.example.com");
        assert_eq!(
            parsed.redirect_uri,
            "https://map.example.com/auth/allianceauth/callback"
        );
        assert_eq!(parsed.permission, DEFAULT_PERMISSION);
        assert_eq!(parsed.permission_claim, "permissions");
        assert!(format!("{parsed:?}").contains("<redacted>"));
        assert!(!format!("{parsed:?}").contains("top-secret-value"));
    }

    #[test]
    fn a_partial_configuration_is_an_error() {
        let mut env = creds();
        env.client_secret = None;
        assert!(matches!(
            AllianceAuthConfig::parse(env),
            Err(ConfigError::Missing("AA_CLIENT_SECRET"))
        ));

        let only_group = AllianceAuthEnv {
            allowed_groups: Some("Mappers".into()),
            ..AllianceAuthEnv::default()
        };
        assert!(AllianceAuthConfig::parse(only_group).is_err());
    }

    #[test]
    fn groups_states_and_the_creator_group_are_read() {
        let mut env = creds();
        env.allowed_groups = Some("Mappers, mappers, Scouts".into());
        env.allowed_states = Some("Member".into());
        env.map_creator_group = Some(" Mappers ".into());
        env.permission_claim = Some("perms".into());
        let parsed = AllianceAuthConfig::parse(env).unwrap().unwrap();
        assert_eq!(parsed.allowed_groups, vec!["Mappers", "Scouts"]);
        assert_eq!(parsed.allowed_states, vec!["Member"]);
        assert_eq!(parsed.map_creator_group.as_deref(), Some("Mappers"));
        assert_eq!(parsed.permission_claim, "perms");
    }

    #[test]
    fn a_url_with_credentials_or_a_bad_claim_name_is_refused() {
        let mut env = creds();
        env.base_url = Some("https://user:secret@auth.example.com".into());
        assert!(AllianceAuthConfig::parse(env).is_err());

        let mut env = creds();
        env.groups_claim = Some("not a claim".into());
        assert!(AllianceAuthConfig::parse(env).is_err());
    }
}
