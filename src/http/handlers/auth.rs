use laravel::auth::{Auth, TwoFactor};
use laravel::hash::Password;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;

use crate::config::modelkeeper::settings;
use crate::http::handlers::dashboard;
use crate::models::{AuditLog, User};

#[laravel::auth::page(login)]
pub async fn show_login() -> View {
    let settings = settings();
    let sso = settings.sso_client().is_some().then_some(settings.sso_name);
    view("auth.login", data! { sso })
}

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required, max_length(255))]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

pub async fn login(auth: Auth<User>, Valid(form): Valid<Login>) -> laravel::Result<Redirect> {
    let Some(user) = auth.validate(&form.email, &form.password).await? else {
        AuditLog::write_as(Some(form.email.clone()), "login.failed", "", "").await?;
        invalid!(email => "These credentials do not match our records.");
    };
    if !user.active {
        // The same words as for a wrong password: do not tell strangers which accounts exist...
        AuditLog::write_as(Some(form.email.clone()), "login.failed", "", "disabled account").await?;
        invalid!(email => "These credentials do not match our records.");
    }
    auth.login(&user).with_two_factor().remember(form.remember).await?;
    signed_in(user, "").await
}

#[laravel::auth::page(two_factor_challenge)]
pub async fn show_challenge(two_factor: TwoFactor<User>) -> laravel::Result<Response> {
    if two_factor.challenged_user().await?.is_none() {
        return Ok(redirect!(show_login).into_response());
    }
    Ok(view("auth.two-factor", ()).into_response())
}

#[laravel::input]
#[validate(anyone)]
pub struct Challenge {
    #[validate(required)]
    code: Password,
}

pub async fn challenge(two_factor: TwoFactor<User>, Valid(form): Valid<Challenge>) -> laravel::Result<Redirect> {
    let user = two_factor.challenged_user().await?;
    if let Err(error) = two_factor.challenge(&form.code).await {
        AuditLog::write_as(user.map(|u| u.email), "login.2fa_failed", "", "").await?;
        return Err(error);
    }
    match user {
        Some(user) => signed_in(user, "").await,
        None => Ok(Redirect::intended(dashboard::index, ())),
    }
}

pub async fn signed_in(mut user: User, how: &str) -> laravel::Result<Redirect> {
    update!(user { last_login_at: laravel::now() }).await?;
    AuditLog::write_as(Some(user.email), "login", "", how).await?;
    Ok(Redirect::intended(dashboard::index, ()))
}

pub async fn logout(auth: Auth<User>) -> laravel::Result<Redirect> {
    AuditLog::write("logout", "", "").await?;
    auth.logout_current_device().await?;
    Ok(redirect!(show_login))
}
