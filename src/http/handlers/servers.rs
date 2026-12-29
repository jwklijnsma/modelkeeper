use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;
use serde_json::json;

use crate::http::handlers::transfers as transfer_pages;
use crate::models::{AuditLog, Project, Server, User};
use crate::services::model_ref::ModelRef;
use crate::services::{ollama, transfers};

pub async fn index() -> laravel::Result<View> {
    let servers = Server::query().order_by(Server::name).get().await?;
    Ok(view("servers.index", data! { servers }))
}

pub async fn create() -> View {
    view("servers.form", data! { server => None::<Server> })
}

#[laravel::input]
#[validate(authenticated)]
pub struct NewServer {
    #[validate(required, max_length(80), unique(Server::name))]
    name: String,
    #[validate(required, max_length(255))]
    url: String,
}

pub async fn store(Valid(form): Valid<NewServer>) -> laravel::Result<Redirect> {
    let server = create!(Server { name: form.name, url: check_url(&form.url)? }).await?;
    AuditLog::write("server.created", &server.name, &server.url).await?;
    let message = format!("Server {} added.", server.name);
    checked(server, message).await
}

pub async fn show(server: Server) -> laravel::Result<View> {
    let host = format!("{}/", ModelRef::host());
    let models: Vec<_> = server
        .installed()
        .iter()
        .map(|m| json!({ "info": m, "from_here": m.name.strip_prefix(&host).and_then(tag_url) }))
        .collect();
    let targets = Project::hosted_names().await?;
    Ok(view("servers.show", data! { server, models, targets }))
}

/// The page of `project/model:tag`.
fn tag_url(name: &str) -> Option<String> {
    let (model, tag) = name.split_once(':')?;
    Some(format!("/models/{model}/{tag}"))
}

pub async fn edit(server: Server) -> View {
    view("servers.form", data! { server })
}

#[laravel::input]
#[validate(authenticated)]
pub struct EditServer {
    #[validate(required, max_length(80), unique(Server::name, ignore = route))]
    name: String,
    #[validate(required, max_length(255))]
    url: String,
}

pub async fn update(mut server: Server, Valid(form): Valid<EditServer>) -> laravel::Result<Redirect> {
    let url = check_url(&form.url)?;
    update!(server { name: form.name, url }).await?;
    AuditLog::write("server.updated", &server.name, &server.url).await?;
    let message = format!("Server {} saved.", server.name);
    checked(server, message).await
}

pub async fn check(server: Server) -> laravel::Result<Redirect> {
    checked(server, "The list is up to date.".into()).await
}

async fn checked(mut server: Server, message: String) -> laravel::Result<Redirect> {
    ollama::check(&mut server).await?;
    let to = redirect!(show, &server);
    Ok(match &server.last_error {
        Some(error) => to.with("warn", format!("{}: {error}", server.name)),
        None => to.with("ok", message),
    })
}

#[laravel::input]
#[validate(authenticated)]
pub struct Import {
    #[validate(required)]
    source: String,
    #[validate(required)]
    project: String,
}

/// Stores a model of this server in the registry.
pub async fn import(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<Import>,
) -> laravel::Result<Redirect> {
    if !server.has(&form.source) {
        invalid!(source => "This server does not have that model.");
    }
    if !Project::hosted_names().await?.contains(&form.project) {
        invalid!(project => "Choose a project for your own models.");
    }
    let Some(model) = ModelRef::for_import(&form.project, &form.source) else {
        invalid!(source => "The name of this model cannot be used in the registry.");
    };
    transfers::push(&user, &server, &model, &form.source).await?;
    AuditLog::write("model.imported", &model.short(), &format!("{} from {}", form.source, server.name)).await?;
    Ok(redirect!(transfer_pages::index).with("ok", format!("{} is pushing {}.", server.name, model.short())))
}

#[laravel::input]
#[validate(authenticated)]
pub struct DeleteModel {
    #[validate(required)]
    model: String,
}

pub async fn delete_model(mut server: Server, Valid(form): Valid<DeleteModel>) -> laravel::Result<Redirect> {
    if !server.has(&form.model) {
        invalid!(model => "This server does not have that model.");
    }
    let to = redirect!(show, &server);
    if let Err(message) = ollama::delete(&server, &form.model).await {
        return Ok(to.with("warn", message));
    }
    AuditLog::write("server.model_deleted", &form.model, &server.name).await?;
    ollama::check(&mut server).await?;
    Ok(to.with("ok", format!("{} removed from {}.", form.model, server.name)))
}

pub async fn destroy(server: Server) -> laravel::Result<Redirect> {
    let name = server.name.clone();
    server.delete().await?;
    AuditLog::write("server.deleted", &name, "").await?;
    Ok(redirect!(index).with("ok", format!("Server {name} removed here. Its models stay where they are.")))
}

pub fn check_url(url: &str) -> laravel::Result<String> {
    let url = url.trim().trim_end_matches('/');
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or_default();
    if host.is_empty() || host.contains(['/', '?', '#', '@', ' ']) {
        invalid!(url => "Use an address like http://192.168.1.20:11434.");
    }
    Ok(url.to_string())
}
