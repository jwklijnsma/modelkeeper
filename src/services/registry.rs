//! The admin API of the registry (registry/src/admin.rs), with its own types.

use laravel::errors::Status;
use laravel::http::client::{self, PendingRequest, Response};
use laravel::prelude::*;
use modelkeeper_registry::{access, admin, events::Event, jobs, state::Knock, store::Cleanup};
use serde::de::DeserializeOwned;

use crate::config::modelkeeper::settings;
use crate::models::{Client, Grant, Project};
use crate::services::model_ref::ModelRef;

/// The messages are meant for people.
#[derive(Debug, thiserror::Error, Status)]
pub enum RegistryError {
    #[error("The registry cannot be reached.")]
    #[status(503)]
    Unreachable,
    #[error("The registry does not accept MK_REGISTRY_TOKEN: use the same value on both sides.")]
    #[status(503)]
    WrongToken,
    #[error("The registry does not have this.")]
    #[status(404)]
    NotFound,
    #[error("The registry refused: {0}.")]
    #[status(422)]
    Refused(String),
    #[error("The registry sent an answer this version does not understand. Update both to the same version.")]
    #[status(502)]
    Version,
}

type Result<T> = std::result::Result<T, RegistryError>;

fn api() -> PendingRequest {
    let settings = settings();
    client::base_url(format!("{}/admin/v1", settings.registry_url.trim_end_matches('/')))
        .token(&settings.registry_token)
        .accept_json()
        .timeout(20.seconds())
}

async fn send(request: PendingRequest) -> Result<Response> {
    let response = request.send().await.map_err(|error| {
        tracing::warn!("registry: {error}");
        RegistryError::Unreachable
    })?;
    if response.successful() {
        return Ok(response);
    }
    Err(match response.status().as_u16() {
        401 => RegistryError::WrongToken,
        404 => RegistryError::NotFound,
        status => {
            let body: Option<serde_json::Value> = response.json().ok();
            let message = body.as_ref().and_then(|b| b["error"].as_str());
            RegistryError::Refused(message.map_or_else(|| format!("HTTP {status}"), str::to_string))
        }
    })
}

async fn read<T: DeserializeOwned>(request: PendingRequest) -> Result<T> {
    send(request).await?.json().map_err(|error| {
        tracing::error!("registry: {error}");
        RegistryError::Version
    })
}

pub async fn status() -> Result<admin::Status> {
    read(api().get("/status")).await
}

pub async fn models() -> Result<Vec<admin::ModelInfo>> {
    read(api().get("/models")).await
}

pub async fn model(project: &str, model: &str) -> Result<admin::ModelInfo> {
    read(api().get(format!("/models/{project}/{model}"))).await
}

pub async fn tag(r: &ModelRef) -> Result<admin::TagDetail> {
    read(api().get(format!("/models/{}/{}/{}", r.project, r.model, r.tag))).await
}

pub async fn delete_tag(r: &ModelRef) -> Result<()> {
    send(api().delete(format!("/models/{}/{}/{}", r.project, r.model, r.tag))).await.map(drop)
}

pub async fn delete_model(project: &str, model: &str) -> Result<()> {
    send(api().delete(format!("/models/{project}/{model}"))).await.map(drop)
}

pub async fn delete_project(project: &str) -> Result<()> {
    send(api().delete(format!("/projects/{project}"))).await.map(drop)
}

pub async fn copy(from: &ModelRef, to: &ModelRef, by: &str) -> Result<()> {
    let body = admin::Copy { from: from.for_registry(), to: to.for_registry(), by: Some(by.into()) };
    send(api().post("/copy").json(body)).await.map(drop)
}

pub async fn cleanup() -> Result<Cleanup> {
    read(api().post("/cleanup").timeout(5.minutes())).await
}

pub async fn events(limit: usize) -> Result<Vec<Event>> {
    read(api().get("/events").query([("limit", limit)])).await
}

/// Servers that tried to log in with a key we do not know yet.
pub async fn knocks() -> Result<Vec<Knock>> {
    read(api().get("/knocks")).await
}

pub async fn start_job(job: &jobs::Request) -> Result<jobs::Job> {
    read(api().post("/jobs").json(job)).await
}

pub async fn jobs() -> Result<Vec<jobs::Job>> {
    read(api().get("/jobs")).await
}

pub async fn cancel_job(id: &str) -> Result<()> {
    send(api().delete("/jobs/{id}").url_parameters([("id", id)])).await.map(drop)
}

/// Sends all projects and clients. The registry replaces what it had, so sending them again is
/// harmless; the scheduler does so every minute, for when the registry was down.
pub async fn send_access() -> laravel::Result<()> {
    let projects = Project::query().order_by(Project::name).get().await?;
    let clients = Client::query()
        .filter(Client::active.eq(true))
        .with(Client::grants.with(Grant::project))
        .order_by(Client::id)
        .get()
        .await?;
    let access = access::Access {
        projects: projects.iter().map(Project::for_registry).collect(),
        clients: clients
            .iter()
            .map(|c| access::Client {
                id: c.id.to_string(),
                name: c.name.clone(),
                public_key: c.public_key.clone(),
                token_sha256: c.token_sha256.clone(),
                grants: c.grants.iter().map(|g| (g.project.name.clone(), g.right())).collect(),
            })
            .collect(),
    };
    send(api().put("/access").json(access)).await?;
    Ok(())
}

/// Sends a change to the registry and redirects with `message`. When the registry is down the
/// change is saved all the same, and the message says so.
pub async fn applied(redirect: Redirect, message: String) -> laravel::Result<Redirect> {
    match send_access().await {
        Ok(()) => Ok(redirect.with("ok", message)),
        Err(error) => match error.downcast_ref::<RegistryError>() {
            Some(e) => Ok(redirect.with("warn", format!("{message} {e} It gets the change as soon as possible."))),
            None => Err(error),
        },
    }
}
