//! Starts transfers and copies their progress from the registry to the database.

use std::collections::HashMap;

use laravel::model::{create, update};
use modelkeeper_registry::jobs::{self, Kind, State};

use crate::models::{Server, Transfer, User};
use crate::services::model_ref::ModelRef;
use crate::services::{ollama, registry};

/// The server downloads a model from the registry.
pub async fn pull(user: &User, server: &Server, model: &ModelRef) -> laravel::Result<Transfer> {
    start(user, server, model, Kind::Pull, None).await
}

/// The server stores its own `source` in the registry as `model`.
pub async fn push(user: &User, server: &Server, model: &ModelRef, source: &str) -> laravel::Result<Transfer> {
    start(user, server, model, Kind::Push, Some(source.to_string())).await
}

async fn start(
    user: &User,
    server: &Server,
    model: &ModelRef,
    kind: Kind,
    source: Option<String>,
) -> laravel::Result<Transfer> {
    let request =
        jobs::Request { kind, server: server.url.clone(), model: model.full(), source, insecure: ModelRef::insecure() };
    let job = registry::start_job(&request).await?;
    create!(Transfer {
        server_id: server.id,
        started_by: &user.name,
        job_id: job.id,
        kind: if kind == Kind::Pull { "pull" } else { "push" },
        model: model.short(),
        state: "running",
        status: job.status,
    })
    .await
}

fn name(state: State) -> &'static str {
    match state {
        State::Running => "running",
        State::Done => "done",
        State::Failed => "failed",
        State::Cancelled => "cancelled",
    }
}

pub async fn refresh() -> laravel::Result<()> {
    let running = Transfer::query().filter(Transfer::state.eq("running")).get().await?;
    if running.is_empty() {
        return Ok(());
    }
    let mut jobs: HashMap<_, _> = registry::jobs().await?.into_iter().map(|j| (j.id.clone(), j)).collect();
    let mut changed = vec![];
    for mut transfer in running {
        let Some(job) = jobs.remove(&transfer.job_id) else {
            // The registry forgets its jobs when it restarts, and that also ends the transfer...
            let status = "The registry was restarted. Start it again: it continues where it was.";
            update!(transfer { state: "failed", status, finished_at: laravel::now() }).await?;
            continue;
        };
        let finished_at = (job.state != State::Running).then(laravel::now);
        update!(transfer {
            state: name(job.state),
            status: job.status,
            completed: job.completed as i64,
            total: job.total as i64,
            finished_at,
        })
        .await?;
        if job.state == State::Done {
            changed.push(transfer.server_id);
        }
    }
    if !changed.is_empty() {
        ollama::check_all(Server::find_many(changed).await?).await?;
    }
    Ok(())
}
