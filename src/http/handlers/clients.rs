use std::collections::BTreeMap;

use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;
use modelkeeper_registry::auth;
use serde_json::json;

use crate::models::{AccessForm, AuditLog, Client, ClientKind, Grant, Project};
use crate::services::model_ref::ModelRef;
use crate::services::registry;

pub async fn index() -> laravel::Result<View> {
    let clients: Vec<_> = Client::query()
        .with(Client::grants.with(Grant::project))
        .order_by(Client::name)
        .get()
        .await?
        .iter()
        .map(|c| {
            let grants: Vec<_> = c.grants.iter().map(|g| json!({ "project": g.project.name, "access": g.access })).collect();
            let fingerprint = c.public_key.as_deref().map(auth::fingerprint);
            json!({ "id": c.id, "name": c.name, "kind": c.kind, "active": c.active, "grants": grants, "fingerprint": fingerprint })
        })
        .collect();
    // The list is useful without the registry too...
    let knocks = registry::knocks().await.unwrap_or_default();
    Ok(view("clients.index", data! { clients, knocks, host => ModelRef::host() }))
}

#[laravel::query]
pub struct Prefill {
    #[default]
    kind: String,
    #[default]
    key: String,
}

pub async fn create(Query(prefill): Query<Prefill>) -> laravel::Result<View> {
    let projects = Project::query().order_by(Project::name).get().await?;
    let kind = if prefill.kind == "token" { ClientKind::Token } else { ClientKind::Ollama };
    let key = Client::parse_key(&prefill.key).unwrap_or_default();
    let access = BTreeMap::<String, String>::new();
    Ok(view("clients.form", data! { client => None::<Client>, kind, key, projects, access }))
}

#[laravel::input]
#[validate(authenticated)]
pub struct NewClient {
    #[validate(
        required,
        regex(r"\A[A-Za-z0-9][A-Za-z0-9 ._-]{0,79}\z").message("Use letters, digits, spaces, dots, dashes and underscores."),
        unique(Client::name)
    )]
    name: String,
    kind: ClientKind,
    public_key: Option<String>,
    #[serde(default)]
    access: AccessForm,
}

pub async fn store(Valid(form): Valid<NewClient>) -> laravel::Result<Redirect> {
    let to = redirect!(index);
    let (client, to) = match form.kind {
        ClientKind::Ollama => {
            let public_key = check_key(form.public_key.as_deref(), None).await?;
            (create!(Client { name: &form.name, kind: form.kind, public_key }).await?, to)
        }
        ClientKind::Token => {
            let (token, token_sha256) = Client::new_token()?;
            let client = create!(Client { name: &form.name, kind: form.kind, token_sha256 }).await?;
            let to = to.with("token", token).with("token_for", client.name.clone());
            (client, to)
        }
    };
    Grant::replace_for_client(&client, &form.access).await?;
    AuditLog::write("client.created", &client.name, "").await?;
    registry::applied(to, format!("Client {} added.", client.name)).await
}

pub async fn edit(client: Client) -> laravel::Result<View> {
    let projects = Project::query().order_by(Project::name).get().await?;
    let grants = Grant::query().filter(Grant::client_id.eq(client.id)).get().await?;
    let access = Grant::by_row(&grants, |g| g.project_id);
    let key = client.public_key.clone().unwrap_or_default();
    Ok(view("clients.form", data! { kind => client.kind, client, key, projects, access }))
}

#[laravel::input]
#[validate(authenticated)]
pub struct EditClient {
    #[validate(
        required,
        regex(r"\A[A-Za-z0-9][A-Za-z0-9 ._-]{0,79}\z").message("Use letters, digits, spaces, dots, dashes and underscores."),
        unique(Client::name, ignore = route)
    )]
    name: String,
    public_key: Option<String>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    access: AccessForm,
}

pub async fn update(mut client: Client, Valid(form): Valid<EditClient>) -> laravel::Result<Redirect> {
    if client.kind == ClientKind::Ollama {
        let public_key = check_key(form.public_key.as_deref(), Some(client.id)).await?;
        update!(client { public_key }).await?;
    }
    update!(client { name: form.name, active: form.active }).await?;
    Grant::replace_for_client(&client, &form.access).await?;
    AuditLog::write("client.updated", &client.name, if client.active { "" } else { "disabled" }).await?;
    registry::applied(redirect!(index), format!("Client {} saved.", client.name)).await
}

pub async fn replace_token(mut client: Client) -> laravel::Result<Redirect> {
    (client.kind == ClientKind::Token).then_some(()).or_abort(404)?;
    let (token, token_sha256) = Client::new_token()?;
    update!(client { token_sha256 }).await?;
    AuditLog::write("client.token_replaced", &client.name, "").await?;
    let to = redirect!(index).with("token", token).with("token_for", client.name.clone());
    registry::applied(to, format!("{} has a new token; the old one no longer works.", client.name)).await
}

pub async fn destroy(client: Client) -> laravel::Result<Redirect> {
    let name = client.name.clone();
    client.delete().await?;
    AuditLog::write("client.deleted", &name, "").await?;
    registry::applied(redirect!(index), format!("Client {name} deleted.")).await
}

async fn check_key(text: Option<&str>, own_id: Option<u64>) -> laravel::Result<String> {
    let Some(key) = Client::parse_key(text.unwrap_or_default()) else {
        invalid!(public_key => "This is not the content of an id_ed25519.pub file.");
    };
    let owner = Client::first_where(Client::public_key.eq(&key)).await?;
    if let Some(owner) = owner.filter(|c| Some(c.id) != own_id) {
        invalid!(public_key => format!("This key already belongs to {}.", owner.name));
    }
    Ok(key)
}
