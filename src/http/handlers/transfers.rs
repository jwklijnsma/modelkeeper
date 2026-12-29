use laravel::prelude::*;
use laravel::view::View;

use crate::models::{AuditLog, Transfer};
use crate::services::registry::{self, RegistryError};
use crate::services::transfers;

pub async fn index() -> laravel::Result<View> {
    transfers::refresh().await?;
    let list = Transfer::query().with(Transfer::server).order_by(Transfer::id.desc()).limit(100).get().await?;
    let running = list.iter().any(|t| t.state == "running");
    Ok(view("transfers", data! { transfers => list, running }))
}

pub async fn cancel(transfer: Transfer) -> laravel::Result<Redirect> {
    match registry::cancel_job(&transfer.job_id).await {
        Ok(()) => AuditLog::write("transfer.cancelled", &transfer.model, "").await?,
        // Finished in the meantime: the list shows how it ended...
        Err(RegistryError::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(redirect!(index))
}
