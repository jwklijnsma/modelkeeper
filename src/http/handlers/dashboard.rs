use laravel::prelude::*;
use laravel::view::View;

use crate::models::{AuditLog, Client, Server};
use crate::services::registry;

#[laravel::auth::page(home)]
pub async fn index() -> laravel::Result<View> {
    let status = registry::status().await?;
    let models = registry::models().await?.len();
    let events = registry::events(12).await?;
    let knocks = registry::knocks().await?.len();
    let servers = Server::query().order_by(Server::name).get().await?;
    let clients = Client::query().count().await?;
    let disk_used = status.disk_total.saturating_sub(status.disk_free);
    Ok(view("dashboard", data! { status, models, events, knocks, servers, clients, disk_used }))
}

pub async fn activity() -> laravel::Result<View> {
    let events = registry::events(500).await?;
    Ok(view("activity", data! { events }))
}

pub async fn cleanup() -> laravel::Result<Redirect> {
    let done = registry::cleanup().await?;
    AuditLog::write("registry.cleanup", "", &format!("{} files, {} bytes", done.blobs, done.bytes)).await?;
    let message = match done.blobs {
        0 => "Nothing to clean up. Files are kept for a day after the last model that used them is gone.".to_string(),
        1 => "Removed 1 file.".to_string(),
        n => format!("Removed {n} files."),
    };
    Ok(Redirect::back().with("ok", message))
}
