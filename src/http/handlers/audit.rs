use laravel::prelude::*;
use laravel::view::View;

use crate::models::AuditLog;

#[laravel::query]
pub struct Search {
    #[default]
    q: String,
}

pub async fn index(Query(search): Query<Search>) -> laravel::Result<View> {
    let mut query = AuditLog::query();
    if !search.q.is_empty() {
        let q = &search.q;
        query =
            query.filter(AuditLog::action.contains(q) | AuditLog::actor.contains(q) | AuditLog::subject.contains(q));
    }
    let logs = query.order_by(AuditLog::id.desc()).limit(500).get().await?;
    Ok(view("audit", data! { logs, q => search.q }))
}
