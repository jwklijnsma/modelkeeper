use laravel::prelude::*;
use laravel::view::View;
use modelkeeper_registry::names;

use crate::models::{AuditLog, Project};
use crate::services::model_ref::ModelRef;
use crate::services::registry;

#[laravel::query]
pub struct Filters {
    #[default]
    q: String,
    #[default]
    project: String,
}

pub async fn index(Query(filters): Query<Filters>) -> laravel::Result<View> {
    let q = filters.q.to_lowercase();
    let mut models = registry::models().await?;
    models.retain(|m| {
        (filters.project.is_empty() || m.project == filters.project)
            && format!("{}/{}", m.project, m.model).to_lowercase().contains(&q)
    });
    models.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at).then_with(|| a.model.cmp(&b.model)));
    let projects = Project::query().order_by(Project::name).pluck(Project::name).await?;
    Ok(view(
        "models.index",
        data! { models, projects, q => filters.q, project => filters.project, host => ModelRef::host() },
    ))
}

pub async fn show(Params((project, model)): Params<(String, String)>) -> laravel::Result<View> {
    check(&project, &model)?;
    let info = registry::model(&project, &model).await?;
    let settings = Project::first_where(Project::name.eq(&project)).await?;
    Ok(view("models.show", data! { info, settings }))
}

pub async fn destroy(Params((project, model)): Params<(String, String)>) -> laravel::Result<Redirect> {
    check(&project, &model)?;
    registry::delete_model(&project, &model).await?;
    AuditLog::write("model.deleted", &format!("{project}/{model}"), "").await?;
    Ok(redirect!(index).with("ok", format!("{project}/{model} deleted with all its tags.")))
}

fn check(project: &str, model: &str) -> laravel::Result<()> {
    (names::valid_project(project) && names::valid_model(model)).then_some(()).or_abort(404)?;
    Ok(())
}
