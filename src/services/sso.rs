//! Single sign-on with any OpenID Connect provider: authentik, Keycloak and the like. The
//! framework does state, PKCE and the exchange of the code; this finds the provider's addresses,
//! checks who issued the token and reads the groups.

use std::sync::OnceLock;

use laravel::auth::social::{self, Driver, PendingRedirect, Profile, Tokens};
use laravel::config::social::Credentials;
use laravel::http::client;
use laravel::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::config::modelkeeper::{Modelkeeper, settings};
use crate::models::Role;

pub const PROVIDER: &str = "oidc";
pub const CALLBACK: &str = "/auth/callback";

/// From `<issuer>/.well-known/openid-configuration`.
#[derive(Clone, Debug, Deserialize)]
struct Endpoints {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
}

static ENDPOINTS: OnceLock<Endpoints> = OnceLock::new();

/// Asks the provider for its addresses, once. The error is meant for people.
async fn discover(issuer: &str) -> Result<(), String> {
    if ENDPOINTS.get().is_some() {
        return Ok(());
    }
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let found: Endpoints = client::get(&url)
        .accept_json()
        .timeout(10.seconds())
        .ensure_successful()
        .await
        .and_then(|response| response.json())
        .map_err(|error| {
            tracing::warn!("single sign-on: {url}: {error}");
            format!("{} does not answer. Try again later, or use your password.", settings().sso_name)
        })?;
    if !same_issuer(&found.issuer, issuer) {
        tracing::warn!("single sign-on: MK_OIDC_ISSUER is {issuer}, the provider calls itself {}", found.issuer);
        return Err("Single sign-on is not set up right: the address of the provider is not its own.".into());
    }
    let _ = ENDPOINTS.set(found);
    Ok(())
}

fn same_issuer(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The login at the provider. None: single sign-on is not set up.
pub async fn provider() -> Option<Result<PendingRedirect, String>> {
    let (issuer, client_id, client_secret) = settings().sso_client()?;
    if let Err(message) = discover(&issuer).await {
        return Some(Err(message));
    }
    let credentials = Credentials { client_id, client_secret, redirect: Some(CALLBACK.into()) };
    Some(Ok(social::provider(PROVIDER).client(credentials)))
}

pub struct Oidc;

impl Driver for Oidc {
    // `provider` above has filled in the addresses before any of these is called.
    fn authorize_url(&self) -> String {
        ENDPOINTS.get().map(|e| e.authorization_endpoint.clone()).unwrap_or_default()
    }

    fn token_url(&self) -> String {
        ENDPOINTS.get().map(|e| e.token_endpoint.clone()).unwrap_or_default()
    }

    fn scopes(&self) -> &[&str] {
        &["openid", "profile", "email"]
    }

    async fn user(&self, tokens: &Tokens<'_>) -> Result<Profile, social::Error> {
        let wrong = |what: &str| social::Error::Provider(format!("single sign-on: {what}"));
        let endpoints = ENDPOINTS.get().ok_or_else(|| wrong("no addresses"))?;
        // Checks that the token is for this client; the issuer is ours to check.
        let claims = tokens.id_token()?;
        if !claims["iss"].as_str().is_some_and(|iss| same_issuer(iss, &endpoints.issuer)) {
            return Err(wrong("the token comes from another issuer"));
        }
        let mut profile = tokens.user_info(&endpoints.userinfo_endpoint).await?;
        if claims["sub"].as_str() != Some(profile.id.as_str()) {
            return Err(wrong("the token and the profile are of different users"));
        }
        // Some providers put the groups in the token only.
        if profile.raw.get("groups").is_none() && !claims["groups"].is_null() {
            profile.raw["groups"] = claims["groups"].clone();
        }
        Ok(profile)
    }
}

/// The names in the `groups` claim. Keycloak can send them as paths: `/admins`.
pub fn groups(claims: &Value) -> Vec<String> {
    let list = claims["groups"].as_array().into_iter().flatten();
    list.filter_map(Value::as_str).map(|g| g.trim_start_matches('/').to_string()).collect()
}

/// What somebody in these groups gets.
#[derive(Debug, PartialEq)]
pub enum Access {
    Refused,
    /// The groups decide, at every sign-in.
    Role(Role),
    /// No groups are set for roles: they are managed here, and new people start as viewer.
    Unmanaged,
}

pub fn access(settings: &Modelkeeper, groups: &[String]) -> Access {
    let in_any = |setting: &str| names(setting).any(|name| groups.iter().any(|g| g == name));
    let is_admin = in_any(&settings.sso_admin_groups);
    let is_operator = in_any(&settings.sso_operator_groups);
    let allowed = names(&settings.sso_allowed_groups).next().is_none() || in_any(&settings.sso_allowed_groups);
    if !allowed && !is_admin && !is_operator {
        return Access::Refused;
    }
    if is_admin {
        return Access::Role(Role::Admin);
    }
    if is_operator {
        return Access::Role(Role::Operator);
    }
    let managed = names(&settings.sso_admin_groups).chain(names(&settings.sso_operator_groups)).next().is_some();
    if managed { Access::Role(Role::Viewer) } else { Access::Unmanaged }
}

fn names(setting: &str) -> impl Iterator<Item = &str> {
    setting.split(',').map(str::trim).filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(allowed: &str, operators: &str, admins: &str) -> Modelkeeper {
        Modelkeeper {
            registry_url: String::new(),
            registry_token: String::new(),
            public_url: String::new(),
            require_2fa: false,
            sso_name: "authentik".into(),
            sso_issuer: String::new(),
            sso_client_id: String::new(),
            sso_client_secret: String::new(),
            sso_allowed_groups: allowed.into(),
            sso_operator_groups: operators.into(),
            sso_admin_groups: admins.into(),
            sso_link_by_email: false,
        }
    }

    fn got(settings: &Modelkeeper, groups: &[&str]) -> Access {
        access(settings, &groups.iter().map(|g| g.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn groups_decide_who_gets_in_and_as_what() {
        let s = with("staff", "ops, gpu", "admins");
        assert_eq!(got(&s, &[]), Access::Refused);
        assert_eq!(got(&s, &["others"]), Access::Refused);
        assert_eq!(got(&s, &["staff"]), Access::Role(Role::Viewer));
        assert_eq!(got(&s, &["gpu"]), Access::Role(Role::Operator));
        assert_eq!(got(&s, &["ops", "admins"]), Access::Role(Role::Admin));
    }

    #[test]
    fn without_role_groups_the_roles_are_managed_here() {
        assert_eq!(got(&with("", "", ""), &[]), Access::Unmanaged);
        assert_eq!(got(&with("staff", "", ""), &["staff"]), Access::Unmanaged);
        assert_eq!(got(&with("staff", "", ""), &["other"]), Access::Refused);
    }

    #[test]
    fn group_names_are_read_from_the_claims() {
        assert_eq!(groups(&serde_json::json!({"groups": ["/admins", "ops", 3]})), ["admins", "ops"]);
        assert!(groups(&serde_json::json!({})).is_empty());
        assert!(groups(&Value::Null).is_empty());
    }
}
