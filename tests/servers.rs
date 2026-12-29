use app::models::{Client, Grant, Project, ProjectKind, Server, Transfer, User};
use app::services::transfers;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

fn tags() -> serde_json::Value {
    json!({"models": [
        {"name": "qwen3:8b", "digest": "ab".repeat(32), "size": 5_200_000_000u64,
         "details": {"parameter_size": "8.2B", "quantization_level": "Q4_K_M"}},
    ]})
}

fn job(state: &str, completed: u64) -> serde_json::Value {
    json!({"id": "j1", "kind": "pull", "server": "http://ollama.test:11434", "model": "x", "state": state,
        "status": "pulling", "completed": completed, "total": 100, "started_at": 1, "finished_at": null})
}

#[laravel::test]
async fn adding_a_server_reads_its_models(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let _http = client::fake().with("*/api/tags", tags()).with("*/api/version", json!({"version": "0.31.2"}));
    app.post("/servers")
        .acting_as(&user)
        .form([("name", "gpu-1"), ("url", "http://ollama.test:11434/")])
        .follow_redirects()
        .await
        .assert_ok()
        .assert_see("qwen3:8b")
        .assert_see("5.2 GB")
        .assert_see("0.31.2");
    Ok(())
}

#[laravel::test]
async fn an_offline_server_keeps_its_old_list(app: Application) -> laravel::Result<()> {
    let _app = app;
    let mut server = Server::factory().create().await?;
    {
        let _http = client::fake().with("*/api/tags", tags());
        app::services::ollama::check(&mut server).await?;
    }
    let _http = client::fake().with("*", client::failed_connection());
    app::services::ollama::check(&mut server).await?;
    assert_eq!(server.last_error.as_deref(), Some("No connection."));
    assert!(server.has("qwen3:8b"));
    Ok(())
}

#[laravel::test]
async fn storing_a_model_of_a_server_starts_a_push(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    create!(Project { name: "team", kind: ProjectKind::Hosted }).await?;
    let mut server = Server::factory().create().await?;
    let http = client::fake()
        .with("*/api/tags", tags())
        .with("*/jobs", client::response().status(202).json(job("running", 0)));
    app::services::ollama::check(&mut server).await?;

    let url = format!("/servers/{}/import", server.id);
    let form = |source| [("source", source), ("project", "team")];
    app.post(url.as_str()).acting_as(&user).form(form("other:1b")).await.assert_invalid(&["source"]);
    app.post(url.as_str()).acting_as(&user).form(form("qwen3:8b")).await.assert_redirect_to("/transfers");
    http.assert_sent(|r| {
        r.url().ends_with("/admin/v1/jobs")
            && r.data()["kind"] == "push"
            && r.data()["source"] == "qwen3:8b"
            && r.data()["model"] == "models.example.net:5000/team/qwen3:8b"
            && r.data()["insecure"] == true
    });
    Ok(())
}

#[laravel::test]
async fn transfers_follow_the_registry(app: Application) -> laravel::Result<()> {
    let _app = app;
    let server = Server::factory().create().await?;
    let transfer = |job_id: &'static str| {
        create!(Transfer {
            server_id: server.id,
            job_id,
            kind: "pull",
            model: "team/a:v1",
            state: "running",
            status: ""
        })
    };
    let (known, lost) = (transfer("j1").await?, transfer("j2").await?);
    let _http = client::fake().with("*/jobs", json!([job("running", 40)])).with("*/api/tags", tags());
    transfers::refresh().await?;
    let known = Transfer::find_or_fail(known.id).await?;
    assert_eq!((known.state.as_str(), known.completed, known.total), ("running", 40, 100));
    // The registry restarted and does not know this one any more.
    assert_eq!(Transfer::find_or_fail(lost.id).await?.state, "failed");
    Ok(())
}

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea";

#[laravel::test]
async fn the_command_sets_up_a_server_once(app: Application) -> laravel::Result<()> {
    let _http = client::fake()
        .with("*/api/tags", tags())
        .with("*/api/version", json!({"version": "0.31.2"}))
        .with("*/admin/v1/access", json!({}));
    let command = format!("modelkeeper:server gpu-1 http://ollama.test:11434 --key {KEY} --push models");
    app.command(&command).await.assert_successful().assert_output_contains("added the project models");

    let server = Server::first_where(Server::name.eq("gpu-1")).await?.unwrap();
    assert!(server.has("qwen3:8b"));
    let client = Client::first_where(Client::name.eq("gpu-1")).await?.unwrap();
    assert_eq!(client.public_key.as_deref(), Some(KEY));
    let grant = Grant::first_where(Grant::client_id.eq(client.id)).await?.unwrap();
    assert_eq!(grant.access, "push");

    // Again: nothing changes, and less access does not take the push away.
    app.command(&command).await.assert_successful().assert_output_contains("Nothing to do");
    app.command(&command.replace("--push", "--pull")).await.assert_successful().assert_output_contains("Nothing to do");
    Ok(())
}

#[laravel::test]
async fn the_command_refuses_a_bad_key(app: Application) -> laravel::Result<()> {
    app.command("modelkeeper:server gpu-1 http://ollama.test:11434 --key nonsense").await.assert_failed();
    assert!(Server::all().await?.is_empty());
    Ok(())
}
