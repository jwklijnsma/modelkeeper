use laravel::prelude::*;

use crate::models::{AuditLog, Transfer};

/// Keeps a year of audit log and three months of transfers.
pub async fn prune() -> laravel::Result<()> {
    let day = 24 * 3600;
    let before = |days: i64| laravel::now() - (days * day).seconds();
    AuditLog::query().filter(AuditLog::created_at.lt(before(365))).delete().await?;
    Transfer::query().filter(Transfer::created_at.lt(before(90)) & Transfer::state.ne("running")).delete().await?;
    Ok(())
}
