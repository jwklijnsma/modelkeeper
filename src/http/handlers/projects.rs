use std::collections::BTreeMap;

use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;

use crate::models::{AccessForm, AuditLog, Client, Grant, Project, ProjectKind};
use crate::services::registry;

pub async fn index() -> laravel::Result<View> {
    let projects = Project::query().order_by(Project::name).get().await?;
    let usage: BTreeMap<_, _> = registry::status().await?.projects.into_iter().map(|p| (p.name.clone(), p)).collect();
    Ok(view("projects.index", data! { projects, usage }))
}

pub async fn create() -> laravel::Result<View> {
    let clients = Client::query().order_by(Client::name).get().await?;
    let access = BTreeMap::<String, String>::new();
    Ok(view("projects.form", data! { project => None::<Project>, clients, access }))
}

#[laravel::input]
#[validate(authenticated)]
pub struct NewProject {
    #[validate(
        required,
        regex(r"\A[a-z0-9][a-z0-9_-]{0,79}\z").message("Use lower case letters, digits, dashes and underscores."),
        unique(Project::name)
    )]
    name: String,
    kind: ProjectKind,
    upstream_url: Option<String>,
    upstream_namespace: Option<String>,
    #[validate(max_length(255))]
    description: Option<String>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    immutable_tags: bool,
    #[validate(min_value(1), max_value(1_000_000))]
    quota_gb: Option<u32>,
    #[validate(max_value(525_600))]
    refresh_minutes: Option<u32>,
    #[validate(min_value(1), max_value(3650))]
    expire_days: Option<u32>,
    #[serde(default)]
    access: AccessForm,
}

pub async fn store(Valid(form): Valid<NewProject>) -> laravel::Result<Redirect> {
    let (mut url, mut namespace) = (None, None);
    if form.kind == ProjectKind::Cache {
        url = Some(upstream_url(form.upstream_url.as_deref())?);
        namespace = Some(upstream_namespace(form.upstream_namespace.as_deref())?);
    }
    let project = create!(Project {
        name: &form.name,
        kind: form.kind,
        description: form.description,
        public: form.public,
        immutable_tags: form.immutable_tags,
        quota_gb: form.quota_gb,
        upstream_url: url,
        upstream_namespace: namespace,
        refresh_minutes: form.refresh_minutes.unwrap_or(60),
        expire_days: form.expire_days,
    })
    .await?;
    Grant::replace_for_project(&project, &form.access).await?;
    AuditLog::write("project.created", &project.name, if project.public { "public" } else { "" }).await?;
    registry::applied(redirect!(index), format!("Project {} created.", project.name)).await
}

pub async fn edit(project: Project) -> laravel::Result<View> {
    let clients = Client::query().order_by(Client::name).get().await?;
    let grants = Grant::query().filter(Grant::project_id.eq(project.id)).get().await?;
    let access = Grant::by_row(&grants, |g| g.client_id);
    Ok(view("projects.form", data! { project, clients, access }))
}

/// Name and kind stay: they are part of the name of every model and decide what is stored.
#[laravel::input]
#[validate(authenticated)]
pub struct EditProject {
    upstream_url: Option<String>,
    upstream_namespace: Option<String>,
    #[validate(max_length(255))]
    description: Option<String>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    immutable_tags: bool,
    #[validate(min_value(1), max_value(1_000_000))]
    quota_gb: Option<u32>,
    #[validate(max_value(525_600))]
    refresh_minutes: Option<u32>,
    #[validate(min_value(1), max_value(3650))]
    expire_days: Option<u32>,
    #[serde(default)]
    access: AccessForm,
}

pub async fn update(mut project: Project, Valid(form): Valid<EditProject>) -> laravel::Result<Redirect> {
    if project.is_cache() {
        let upstream_url = upstream_url(form.upstream_url.as_deref())?;
        let upstream_namespace = upstream_namespace(form.upstream_namespace.as_deref())?;
        update!(project { upstream_url, upstream_namespace }).await?;
    }
    update!(project {
        description: form.description,
        public: form.public,
        immutable_tags: form.immutable_tags,
        quota_gb: form.quota_gb,
        refresh_minutes: form.refresh_minutes.unwrap_or(60),
        expire_days: form.expire_days,
    })
    .await?;
    Grant::replace_for_project(&project, &form.access).await?;
    AuditLog::write("project.updated", &project.name, if project.public { "public" } else { "" }).await?;
    registry::applied(redirect!(index), format!("Project {} saved.", project.name)).await
}

#[laravel::input]
#[validate(authenticated)]
pub struct DeleteProject {
    #[validate(required)]
    confirm: String,
}

pub async fn destroy(project: Project, Valid(form): Valid<DeleteProject>) -> laravel::Result<Redirect> {
    if form.confirm != project.name {
        invalid!(confirm => "Type the name of the project to delete it.");
    }
    // The models first: once the project is gone here, nothing points at them any more...
    registry::delete_project(&project.name).await?;
    let name = project.name.clone();
    project.delete().await?;
    AuditLog::write("project.deleted", &name, "").await?;
    registry::applied(redirect!(index), format!("Project {name} and its models deleted.")).await
}

fn upstream_url(url: Option<&str>) -> laravel::Result<String> {
    let url = url.unwrap_or_default().trim().trim_end_matches('/');
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or_default();
    if host.is_empty() || host.contains(['/', '?', '#', '@', ' ']) {
        invalid!(upstream_url => "Use an address like https://registry.ollama.ai.");
    }
    Ok(url.to_string())
}

fn upstream_namespace(namespace: Option<&str>) -> laravel::Result<String> {
    let namespace = namespace.unwrap_or_default().trim();
    if !modelkeeper_registry::names::valid_project(namespace) {
        invalid!(upstream_namespace => "Use the part before the slash, for example library.");
    }
    Ok(namespace.to_string())
}
