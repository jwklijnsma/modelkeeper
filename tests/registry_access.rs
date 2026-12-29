//! What the panel sends to the registry when projects and clients change.

use app::models::{Client, ClientKind, Grant, Project, ProjectKind, User};
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use modelkeeper_registry::access::{Access, Right};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea";

/// The last access set that was sent, read with the registry's own types and checks.
fn accepted(request: &client::Request) -> Option<Access> {
    let access = request.url().ends_with("/admin/v1/access").then(|| request.json::<Access>().ok()).flatten()?;
    access.check().ok().map(|()| access)
}

#[laravel::test]
async fn approving_a_server_gives_it_its_rights(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let team = create!(Project { name: "team", kind: ProjectKind::Hosted }).await?;
    let cache = create!(Project {
        name: "library",
        kind: ProjectKind::Cache,
        upstream_url: "https://registry.ollama.ai",
        upstream_namespace: "library",
    })
    .await?;
    let http = client::fake().with("registry.test*", json!({}));
    app.post("/clients")
        .acting_as(&user)
        .form([
            ("name".to_string(), "gpu-1".to_string()),
            ("kind".into(), "ollama".into()),
            ("public_key".into(), format!("ssh-ed25519 {KEY} ollama@gpu-1")),
            (format!("access[{}]", team.id), "push".into()),
            (format!("access[{}]", cache.id), "push".into()),
        ])
        .await
        .assert_redirect_to("/clients")
        .assert_session_present("ok");

    http.assert_sent(|request| {
        accepted(request).is_some_and(|access| {
            let gpu = &access.clients[0];
            request.has_header("authorization", "Bearer test-token-0123456789abcdef")
                && gpu.public_key.as_deref() == Some(KEY)
                && gpu.grants["team"] == Right::Push
                && gpu.grants["library"] == Right::Pull // nobody pushes to a cache
                && access.project("library").is_some_and(|p| p.upstream.is_some())
        })
    });
    Ok(())
}

#[laravel::test]
async fn a_change_is_kept_when_the_registry_is_down(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let _http = client::fake().with("*", client::failed_connection());
    app.post("/projects")
        .acting_as(&user)
        .form([("name", "team"), ("kind", "hosted")])
        .await
        .assert_redirect_to("/projects")
        .assert_session_where("warn", |text: String| text.contains("cannot be reached"));
    assert!(Project::query().filter(Project::name.eq("team")).exists().await?);
    // Pages that need the registry say so.
    app.get("/models").acting_as(&user).await.assert_status(503).assert_see("The registry cannot be reached.");
    app.get("/clients").acting_as(&user).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn a_token_is_shown_once_and_stored_as_a_hash(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let _http = client::fake().with("registry.test*/knocks", json!([])).with("registry.test*", json!({}));
    let response = app.post("/clients").acting_as(&user).form([("name", "ci"), ("kind", "token")]).await;
    response.assert_session_where("token", |token: String| token.starts_with("mk_") && token.len() == 67);
    let client = Client::query().first_or_fail().await?;
    assert_eq!(client.kind, ClientKind::Token);
    assert_eq!(client.token_sha256.map(|h| h.len()), Some(64));
    Ok(())
}

#[laravel::test]
async fn bad_input_is_refused(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let http = client::fake();
    create!(Client { name: "gpu-1", kind: ClientKind::Ollama, public_key: KEY }).await?;
    let post = |url: &'static str, form: Vec<(&'static str, &'static str)>| app.post(url).acting_as(&user).form(form);

    for name in ["Team", "a b", "../x", "a.b", ""] {
        post("/projects", vec![("name", name), ("kind", "hosted")]).await.assert_invalid(&["name"]);
    }
    let cache = |url| vec![("name", "c"), ("kind", "cache"), ("upstream_url", url), ("upstream_namespace", "library")];
    for url in ["", "file:///etc/passwd", "https://", "https://user@host", "https://host/path"] {
        post("/projects", cache(url)).await.assert_invalid(&["upstream_url"]);
    }
    let key = |key| vec![("name", "new"), ("kind", "ollama"), ("public_key", key)];
    post("/clients", key("ssh-rsa AAAA")).await.assert_invalid(&["public_key"]);
    post("/clients", key(KEY)).await.assert_invalid(&["public_key"]); // belongs to gpu-1
    post("/servers", vec![("name", "x"), ("url", "http://host/path")]).await.assert_invalid(&["url"]);
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test]
async fn deleting_a_project_needs_its_name_and_removes_the_models_first(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let project = create!(Project { name: "team", kind: ProjectKind::Hosted }).await?;
    let client = Client::factory().create().await?;
    create!(Grant { client_id: client.id, project_id: project.id, access: "pull" }).await?;

    let http = client::fake().with("registry.test*", json!({}));
    app.delete("/projects/team").acting_as(&user).form([("confirm", "nope")]).await.assert_invalid(&["confirm"]);
    http.assert_nothing_sent();
    app.delete("/projects/team").acting_as(&user).form([("confirm", "team")]).await.assert_redirect_to("/projects");
    http.assert_sent(|r| r.url().ends_with("/admin/v1/projects/team"));
    assert_eq!(Project::query().count().await?, 0);
    assert_eq!(Grant::query().count().await?, 0);
    Ok(())
}
