use laravel::auth::Auth;
use laravel::context;
use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::config::modelkeeper::settings;
use crate::http::handlers::{account, auth, sso};
use crate::models::{Role, User};

/// No framing, no inline scripts or styles, no copies of pages in the browser's cache.
#[middleware]
pub async fn browser_hardening(request: Request, next: Next) -> Response {
    let asset = request.path().starts_with("/css/") || request.path().starts_with("/js/");
    let secure = request.is_secure();
    let mut response = next.run(request).await;
    for (name, value) in [
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("permissions-policy", "camera=(), microphone=(), geolocation=()"),
        (
            "content-security-policy",
            "default-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'self'; form-action 'self'; \
             frame-ancestors 'none'",
        ),
    ] {
        response = response.with_header(name, value);
    }
    if !asset {
        response = response.with_header("cache-control", "no-store, private");
    }
    if secure {
        response = response.with_header("strict-transport-security", "max-age=31536000; includeSubDomains");
    }
    response
}

/// What every page and every audit entry needs to know about this request.
#[middleware]
pub async fn share_page_data(request: Request, next: Next) -> laravel::Result<Response> {
    let user: Option<User> = request.user().await?;
    context::add_hidden("ip", request.ip().to_string());
    if let Some(user) = &user {
        context::add_hidden("actor", user.email.clone());
    }
    laravel::view::share("can_edit", user.as_ref().is_some_and(|u| u.role >= Role::Operator));
    laravel::view::share("is_admin", user.as_ref().is_some_and(|u| u.role == Role::Admin));
    laravel::view::share("path", request.path().to_string());
    laravel::view::share("me", user);
    Ok(next.run(request).await)
}

/// Signs out disabled accounts, and keeps people on their account page until they have set up
/// two-factor authentication when that is mandatory.
#[middleware]
pub async fn check_account(
    auth: Auth<User>,
    session: Session,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    let Some(user) = auth.user().await? else {
        return Ok(next.run(request).await);
    };
    if !user.active {
        auth.logout_current_device().await?;
        return Ok(redirect!(auth::show_login).with("warn", "This account is disabled.").into_response());
    }
    let own_page = request.path().starts_with("/account") || request.path() == "/logout";
    // With single sign-on the second factor is up to the provider...
    let by_sso = session.get::<bool>(sso::SESSION_KEY).unwrap_or(false);
    if settings().require_2fa && !user.has_two_factor() && !by_sso && !own_page {
        let message = "Two-factor authentication is required here. Set it up to continue.";
        return Ok(redirect!(account::show).with("warn", message).into_response());
    }
    Ok(next.run(request).await)
}

#[middleware]
pub async fn operators_only(
    Authenticated(user): Authenticated<User>,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    require(user, Role::Operator, request, next).await
}

#[middleware]
pub async fn admins_only(
    Authenticated(user): Authenticated<User>,
    request: Request,
    next: Next,
) -> laravel::Result<Response> {
    require(user, Role::Admin, request, next).await
}

async fn require(user: User, role: Role, request: Request, next: Next) -> laravel::Result<Response> {
    if user.role < role {
        return Err(laravel::abort(403));
    }
    Ok(next.run(request).await)
}
