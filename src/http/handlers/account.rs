use laravel::auth::{Auth, TwoFactor};
use laravel::hash::Password;
use laravel::prelude::*;
use laravel::view::View;

use crate::config::modelkeeper::settings;
use crate::models::{AuditLog, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    two_factor: TwoFactor<User>,
    session: Session,
) -> laravel::Result<View> {
    // The recovery codes are shown once, right after setting up...
    let fresh = session.get::<bool>("show_recovery_codes").unwrap_or(false);
    let codes = user.two_factor.as_ref().map(|c| c.recovery_codes().iter().map(|c| c.to_string()).collect::<Vec<_>>());
    let codes_left = codes.as_ref().map(Vec::len);
    let recovery_codes = codes.filter(|_| fresh);
    let setup = match two_factor.pending()? {
        Some(setup) => Some((setup.qr_code_svg()?.to_string(), setup.secret().to_string())),
        None => None,
    };
    let (qr, secret) = setup.unzip();
    let qr = qr.map(|svg| format!("data:image/svg+xml,{}", percent_encode(&svg)));
    let has_two_factor = user.has_two_factor();
    let required = settings().require_2fa;
    let has_password = user.password.is_some();
    let sso = user.sso_id.is_some().then(|| settings().sso_name);
    Ok(view(
        "account",
        data! { user, has_two_factor, recovery_codes, codes_left, qr, secret, required, has_password, sso },
    ))
}

/// For a data: URL in an <img>, which the content security policy allows (inline SVG styles are not).
fn percent_encode(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len() * 2);
    for byte in svg.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' | b'=' | b' ' | b',' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdatePassword {
    #[validate(required, current_password)]
    current_password: Password,
    #[validate(required, password(min = 12), confirmed)]
    password: Password,
}

pub async fn update_password(auth: Auth<User>, Valid(form): Valid<UpdatePassword>) -> laravel::Result<Redirect> {
    let _ = &form.current_password;
    auth.update_password(&form.password).await?;
    AuditLog::write("account.password_changed", "", "").await?;
    Ok(redirect!(show).with("ok", "Password changed. Your other sessions were signed out."))
}

pub async fn enable_two_factor(two_factor: TwoFactor<User>) -> laravel::Result<Redirect> {
    two_factor.enable().await?;
    Ok(redirect!(show))
}

#[laravel::input]
#[validate(authenticated)]
pub struct ConfirmTwoFactor {
    #[validate(required)]
    code: Password,
}

pub async fn confirm_two_factor(
    two_factor: TwoFactor<User>,
    Valid(form): Valid<ConfirmTwoFactor>,
) -> laravel::Result<Redirect> {
    two_factor.confirm(&form.code).await?;
    AuditLog::write("account.2fa_enabled", "", "").await?;
    Ok(redirect!(show).with("ok", "Two-factor authentication is on.").with("show_recovery_codes", true))
}

#[laravel::input]
#[validate(authenticated)]
pub struct DisableTwoFactor {
    #[validate(required, current_password)]
    current_password: Password,
}

pub async fn disable_two_factor(
    two_factor: TwoFactor<User>,
    Valid(form): Valid<DisableTwoFactor>,
) -> laravel::Result<Redirect> {
    let _ = &form.current_password;
    if settings().require_2fa {
        return Ok(redirect!(show).with("warn", "Two-factor authentication is mandatory on this server."));
    }
    two_factor.disable().await?;
    AuditLog::write("account.2fa_disabled", "", "").await?;
    Ok(redirect!(show).with("ok", "Two-factor authentication is off."))
}
