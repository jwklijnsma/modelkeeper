use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::Server;

/// One model on its way from the registry to a server (`pull`) or the other way (`push`).
#[model]
pub struct Transfer {
    pub id: u64,
    pub server_id: u64,
    pub started_by: Option<String>,
    pub job_id: String,
    pub kind: String,
    pub model: String,
    pub state: String,
    pub status: String,
    #[default]
    pub completed: i64,
    #[default]
    pub total: i64,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
}
