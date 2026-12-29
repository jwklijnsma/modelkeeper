use app::models::{AuditLog, Role, User};
use laravel::auth::TwoFactorCredentials;
use laravel::model::create;
use laravel::testing::prelude::*;

const PASSWORD: &str = "correct horse battery";

#[laravel::test]
async fn guests_are_sent_to_the_sign_in_page(app: Application) {
    for page in ["/", "/models", "/clients", "/users", "/audit"] {
        app.get(page).await.assert_redirect_to("/login");
    }
    app.get("/login")
        .await
        .assert_ok()
        .assert_header("x-frame-options", "DENY")
        .assert_header_contains("content-security-policy", "default-src 'self'")
        .assert_header_contains("cache-control", "no-store");
}

#[laravel::test]
async fn people_sign_in_with_email_and_password(app: Application) -> laravel::Result<()> {
    let user = create!(User::factory() { email: "eva@example.com" }).await?;
    app.post("/login")
        .form([("email", "Eva@Example.com"), ("password", PASSWORD)])
        .await
        .assert_redirect_to("/")
        .assert_authenticated_as(&user);
    let entry = AuditLog::query().first_or_fail().await?;
    assert_eq!((entry.action.as_str(), entry.actor.as_deref()), ("login", Some("eva@example.com")));
    Ok(())
}

#[laravel::test]
async fn a_disabled_account_gets_the_same_answer_as_a_wrong_password(app: Application) -> laravel::Result<()> {
    create!(User::factory() { email: "eva@example.com" }).await?;
    create!(User::factory() { email: "off@example.com", active: false }).await?;
    for (email, password) in
        [("eva@example.com", "wrong"), ("nobody@example.com", PASSWORD), ("off@example.com", PASSWORD)]
    {
        app.post("/login")
            .from("/login")
            .form([("email", email), ("password", password)])
            .follow_redirects()
            .await
            .assert_see("These credentials do not match our records.")
            .assert_guest();
    }
    assert_eq!(AuditLog::query().filter(AuditLog::action.eq("login.failed")).count().await?, 3);
    Ok(())
}

#[laravel::test]
async fn the_second_factor_is_asked_for(app: Application) -> laravel::Result<()> {
    let credentials = TwoFactorCredentials::generate()?;
    let user = create!(User::factory() { email: "eva@example.com", two_factor: &credentials }).await?;
    let first = app.post("/login").form([("email", "eva@example.com"), ("password", PASSWORD)]).await;
    first.assert_redirect_to("/two-factor").assert_guest();
    assert_eq!(AuditLog::query().filter(AuditLog::action.eq("login")).count().await?, 0);
    app.post("/two-factor")
        .with_cookies_from(&first)
        .form([("code", credentials.current_code())])
        .await
        .assert_authenticated_as(&user);
    Ok(())
}

#[laravel::test]
async fn disabling_an_account_ends_its_session(app: Application) -> laravel::Result<()> {
    let user = create!(User::factory() { active: false }).await?;
    app.get("/clients").acting_as(&user).await.assert_redirect_to("/login").assert_guest();
    Ok(())
}

fn strict() -> Application {
    app::testing::configure().with_env("MK_REQUIRE_2FA", "true").create()
}

#[laravel::test(app = strict)]
async fn mandatory_two_factor_keeps_people_on_their_account_page(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    app.get("/clients").acting_as(&user).await.assert_redirect_to("/account");
    app.get("/account").acting_as(&user).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn roles(app: Application) -> laravel::Result<()> {
    let viewer = User::factory().role(Role::Viewer).create().await?;
    let operator = User::factory().role(Role::Operator).create().await?;
    app.get("/servers").acting_as(&viewer).await.assert_ok().assert_dont_see("Add a server");
    for page in ["/servers/create", "/projects/create", "/clients/create", "/users", "/audit"] {
        app.get(page).acting_as(&viewer).await.assert_forbidden();
    }
    app.post("/servers").acting_as(&viewer).form([("name", "x"), ("url", "http://x")]).await.assert_forbidden();
    app.delete("/models/team/a").acting_as(&viewer).await.assert_forbidden();
    app.get("/servers/create").acting_as(&operator).await.assert_ok();
    app.get("/users").acting_as(&operator).await.assert_forbidden();
    Ok(())
}

#[laravel::test]
async fn there_is_always_an_administrator(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    let url = format!("/users/{}", admin.id);
    app.put(url.as_str())
        .acting_as(&admin)
        .form([("name", "A"), ("email", "a@example.com"), ("role", "viewer"), ("active", "true")])
        .await
        .assert_invalid(&["role"]);
    app.delete(url.as_str()).acting_as(&admin).await;
    assert_eq!(User::find_or_fail(admin.id).await?.role, Role::Admin);
    Ok(())
}
