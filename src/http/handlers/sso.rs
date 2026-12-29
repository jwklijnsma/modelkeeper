use laravel::auth::Auth;
use laravel::auth::social;
use laravel::model::{create, update};
use laravel::prelude::*;

use crate::config::modelkeeper::settings;
use crate::http::handlers::auth as sign_in;
use crate::models::{AuditLog, Role, User};
use crate::services::sso::{self, Access};

/// Marks a session whose second factor is the provider's business.
pub const SESSION_KEY: &str = "signed_in_with_sso";

/// Sends the browser to the provider.
pub async fn redirect() -> laravel::Result<Redirect> {
    match sso::provider().await.or_abort(404)? {
        Ok(provider) => provider.redirect(),
        Err(message) => Ok(back(message)),
    }
}

/// The browser comes back from the provider.
pub async fn callback(auth: Auth<User>, session: Session) -> laravel::Result<Redirect> {
    let provider = match sso::provider().await.or_abort(404)? {
        Ok(provider) => provider,
        Err(message) => return Ok(back(message)),
    };
    let profile = match provider.user().await {
        Ok(profile) => profile,
        Err(social::Error::Denied) => return Ok(back("Signing in was cancelled.")),
        Err(social::Error::InvalidState) => return Ok(back("That took too long. Please sign in again.")),
        Err(error) => return Err(error.into()),
    };
    let Some(user) = account_of(&profile).await? else {
        let who = profile.email.as_ref().map_or(profile.id.as_str(), |e| e.address.as_str());
        AuditLog::write_as(Some(who.to_string()), "login.failed", "", "single sign-on: no access").await?;
        return Ok(back("Your account has no access to this panel. Ask an administrator."));
    };
    // Not remembered on the device: the provider decides how long somebody stays signed in...
    auth.login(&user).await?;
    session.put(SESSION_KEY, true);
    sign_in::signed_in(user, "single sign-on").await
}

fn back(message: impl Into<String>) -> Redirect {
    redirect!(sign_in::show_login).with("warn", message.into())
}

/// The account of this person, made or linked at the first sign-in. None: no access.
async fn account_of(profile: &social::User) -> laravel::Result<Option<User>> {
    let role = match sso::access(&settings(), &sso::groups(&profile.raw)) {
        Access::Refused => return Ok(None),
        Access::Role(role) => Some(role),
        Access::Unmanaged => None,
    };
    let known = User::first_where(User::sso_id.eq(&profile.id)).await?;
    let mut user = match known {
        Some(user) => user,
        None => {
            let Some(email) = profile.email.as_ref() else { return Ok(None) };
            let address = email.address.to_lowercase();
            match User::first_where(User::email.eq(&address)).await? {
                // An address that nobody checked could be anybody's: linking by it is a choice...
                Some(user) if user.sso_id.is_some() || !(email.verified || settings().sso_link_by_email) => {
                    return Ok(None);
                }
                Some(mut user) => {
                    update!(user { sso_id: &profile.id }).await?;
                    AuditLog::write_as(Some(address), "user.sso_linked", &user.email, "").await?;
                    user
                }
                None => {
                    let user = create!(User {
                        name: profile.name.as_deref().unwrap_or(&address),
                        email: &address,
                        role: role.unwrap_or(Role::Viewer),
                        sso_id: &profile.id,
                    })
                    .await?;
                    AuditLog::write_as(Some(address), "user.created", &user.email, "single sign-on").await?;
                    user
                }
            }
        }
    };
    if !user.active {
        return Ok(None);
    }
    if let Some(role) = role.filter(|role| *role != user.role) {
        // Somebody must be able to manage this panel, also when the groups are wrong...
        if role == Role::Admin || !user.is_last_admin().await? {
            update!(user { role }).await?;
            let details = format!("{role:?} by group").to_lowercase();
            AuditLog::write_as(Some(user.email.clone()), "user.updated", &user.email, &details).await?;
        }
    }
    Ok(Some(user))
}
