use app::models::{AuditLog, Role, User};
use laravel::Application;
use laravel::auth::social;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

fn with_sso() -> Application {
    app::testing::configure()
        .with_envs([
            ("MK_OIDC_ISSUER", "https://sso.test/application/o/modelkeeper/"),
            ("MK_OIDC_CLIENT_ID", "modelkeeper"),
            ("MK_OIDC_CLIENT_SECRET", "secret"),
            ("MK_OIDC_NAME", "authentik"),
            ("MK_OIDC_ALLOWED_GROUPS", "staff"),
            ("MK_OIDC_ADMIN_GROUPS", "admins"),
            ("MK_REQUIRE_2FA", "true"),
        ])
        .create()
}

/// The provider's own description of itself.
fn provider() -> impl Sized {
    client::fake().with(
        "https://sso.test/*",
        json!({
            "issuer": "https://sso.test/application/o/modelkeeper/",
            "authorization_endpoint": "https://sso.test/authorize",
            "token_endpoint": "https://sso.test/token",
            "userinfo_endpoint": "https://sso.test/userinfo",
        }),
    )
}

fn eva(groups: &[&str]) -> social::FakeUser {
    social::User::fake("eva-1").name("Eva").unverified_email("Eva@example.com").raw(json!({ "groups": groups }))
}

#[laravel::test]
async fn it_is_off_until_it_is_set_up(app: Application) {
    app.get("/login").await.assert_ok().assert_dont_see("/auth/login");
    app.get("/auth/login").await.assert_not_found();
    app.get("/auth/callback").await.assert_not_found();
}

#[laravel::test(app = with_sso)]
async fn the_groups_decide_the_role(app: Application) -> laravel::Result<()> {
    let _http = provider();
    app.get("/login").await.assert_see("Sign in with authentik");
    let social = social::fake().with("oidc", eva(&["staff", "admins"]));
    app.get("/auth/login").await.assert_redirect();
    social.assert_redirected("oidc");
    let back = app.get("/auth/callback").await;
    back.assert_redirect_to("/");
    let user = User::first_where(User::email.eq("eva@example.com")).await?.unwrap();
    assert_eq!((user.role, user.name.as_str(), user.password.is_none()), (Role::Admin, "Eva", true));
    // No second factor here: that is up to the provider.
    app.get("/account").with_cookies_from(&back).await.assert_ok().assert_see("linked to authentik");
    app.get("/users").with_cookies_from(&back).await.assert_ok();
    drop(social);

    // Another administrator, or the last one would keep the role.
    create!(User::factory() { role: Role::Admin }).await?;
    let _social = social::fake().with("oidc", eva(&["staff"]));
    app.get("/auth/callback").await.assert_redirect_to("/");
    let user = User::first_where(User::email.eq("eva@example.com")).await?.unwrap();
    assert_eq!(user.role, Role::Viewer);
    assert_eq!(User::query().count().await?, 2);
    Ok(())
}

#[laravel::test(app = with_sso)]
async fn others_do_not_get_in(app: Application) -> laravel::Result<()> {
    let _http = provider();
    let _social = social::fake().with("oidc", eva(&["visitors"]));
    app.get("/auth/callback").follow_redirects().await.assert_see("has no access to this panel").assert_guest();
    assert_eq!(User::query().count().await?, 0);
    let entry = AuditLog::query().first_or_fail().await?;
    assert_eq!((entry.action.as_str(), entry.actor.as_deref()), ("login.failed", Some("Eva@example.com")));
    Ok(())
}

#[laravel::test(app = with_sso)]
async fn an_address_nobody_checked_does_not_open_an_existing_account(app: Application) -> laravel::Result<()> {
    let _http = provider();
    create!(User::factory() { email: "eva@example.com", role: Role::Admin }).await?;
    let social = social::fake().with("oidc", eva(&["staff"]));
    app.get("/auth/callback").await.assert_redirect_to("/login").assert_guest();
    drop(social);

    // A verified one does.
    let checked = social::User::fake("eva-1").verified_email("eva@example.com").raw(json!({ "groups": ["admins"] }));
    let _social = social::fake().with("oidc", checked);
    app.get("/auth/callback").await.assert_redirect_to("/");
    let user = User::query().first_or_fail().await?;
    assert_eq!((user.sso_id.as_deref(), user.password.is_some()), (Some("eva-1"), true));
    Ok(())
}

#[laravel::test(app = with_sso)]
async fn a_disabled_account_stays_out(app: Application) -> laravel::Result<()> {
    let _http = provider();
    create!(User::factory() { email: "eva@example.com", sso_id: "eva-1", active: false }).await?;
    let _social = social::fake().with("oidc", eva(&["admins"]));
    app.get("/auth/callback").await.assert_redirect_to("/login").assert_guest();
    Ok(())
}

#[laravel::test(app = with_sso)]
async fn the_last_administrator_keeps_the_role(app: Application) -> laravel::Result<()> {
    let _http = provider();
    create!(User::factory() { email: "eva@example.com", sso_id: "eva-1", role: Role::Admin }).await?;
    let _social = social::fake().with("oidc", eva(&["staff"]));
    app.get("/auth/callback").await.assert_redirect_to("/");
    assert_eq!(User::query().first_or_fail().await?.role, Role::Admin);
    Ok(())
}

#[laravel::test(app = with_sso)]
async fn the_password_way_in_still_asks_for_two_factor(app: Application) -> laravel::Result<()> {
    let _http = provider();
    create!(User::factory() { email: "eva@example.com", sso_id: "eva-1", role: Role::Admin }).await?;
    let _social = social::fake().with("oidc", eva(&["admins"]));
    let by_sso = app.get("/auth/callback").await;
    app.get("/models").with_cookies_from(&by_sso).await.assert_dont_see("Two-factor authentication is required");
    let out = app.post("/logout").with_cookies_from(&by_sso).await;
    let by_password = app
        .post("/login")
        .with_cookies_from(&out)
        .form([("email", "eva@example.com"), ("password", "correct horse battery")])
        .await;
    app.get("/clients").with_cookies_from(&by_password).await.assert_redirect_to("/account");
    Ok(())
}
