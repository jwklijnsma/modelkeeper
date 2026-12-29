//! Reads what the Ollama servers have, and removes models from them.

use laravel::http::client;
use laravel::model::update;
use laravel::prelude::*;
use laravel::stream::{self, StreamExt};
use serde::Deserialize;
use serde_json::json;

use crate::models::{Server, ServerModel};

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    details: Details,
}

#[derive(Default, Deserialize)]
struct Details {
    parameter_size: Option<String>,
    quantization_level: Option<String>,
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

/// Asks one server and stores the answer. A server that does not answer keeps its old list.
pub async fn check(server: &mut Server) -> laravel::Result<()> {
    match read_models(&server.url).await {
        Err(error) => update!(server { checked_at: laravel::now(), last_error: error }).await?,
        Ok(models) => {
            let version = read_version(&server.url).await;
            update!(server { checked_at: laravel::now(), last_error: None::<String>, version, models }).await?
        }
    };
    Ok(())
}

/// Asks several servers at the same time.
pub async fn check_all(servers: Vec<Server>) -> laravel::Result<Vec<Server>> {
    let answers: Vec<laravel::Result<Server>> = stream::iter(servers)
        .map(async |mut server| {
            check(&mut server).await?;
            Ok(server)
        })
        .buffered(8)
        .collect()
        .await;
    answers.into_iter().collect()
}

async fn read_models(url: &str) -> Result<Vec<ServerModel>, String> {
    let response = client::get(format!("{url}/api/tags"))
        .accept_json()
        .timeout(5.seconds())
        .await
        .map_err(|_| "No connection.".to_string())?;
    let status = response.status().as_u16();
    let tags: Tags = match response.json() {
        Ok(tags) if status == 200 => tags,
        _ => return Err(format!("This does not look like Ollama (HTTP {status}).")),
    };
    let mut models: Vec<_> = tags
        .models
        .into_iter()
        .map(|t| ServerModel {
            name: t.name,
            digest: t.digest,
            size: t.size,
            parameters: t.details.parameter_size.filter(|s| !s.is_empty()),
            quantization: t.details.quantization_level.filter(|s| !s.is_empty()),
        })
        .collect();
    models.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(models)
}

async fn read_version(url: &str) -> Option<String> {
    let response = client::get(format!("{url}/api/version")).accept_json().timeout(5.seconds()).await.ok()?;
    response.json::<Version>().ok().map(|v| v.version.chars().take(60).collect())
}

/// Removes a model from a server. The error is meant for people.
pub async fn delete(server: &Server, model: &str) -> Result<(), String> {
    let response = client::delete(format!("{}/api/delete", server.url))
        .json(json!({ "model": model }))
        .await
        .map_err(|_| format!("{} cannot be reached.", server.name))?;
    if response.successful() {
        return Ok(());
    }
    let body: Option<serde_json::Value> = response.json().ok();
    let message = body.as_ref().and_then(|b| b["error"].as_str());
    Err(message
        .map_or_else(|| format!("{} answered HTTP {}.", server.name, response.status().as_u16()), str::to_string))
}
