//! The admin API the panel uses, on its own port. Every call needs the shared token, except the
//! metrics and the health check.

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use std::{io, sync::Arc, time::Duration};

use crate::{
    access::Access,
    auth, cache, jobs, names,
    registry::{TagError, record, set_tag},
    state::App,
    store::{Cleanup, Store, blocking},
};

type Shared = State<Arc<App>>;
type Reply<T> = Result<Json<T>, Error>;

pub struct Error(StatusCode, String);

impl Error {
    fn bad(m: impl Into<String>) -> Self {
        Self(StatusCode::UNPROCESSABLE_ENTITY, m.into())
    }
    fn missing() -> Self {
        Self(StatusCode::NOT_FOUND, "not found".into())
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        tracing::error!("admin: {e}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("storage: {e}"))
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({"error": self.1}))).into_response()
    }
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/status", get(status))
        .route("/access", put(set_access))
        .route("/models", get(models))
        .route("/models/{project}/{model}", get(model).delete(delete_model))
        .route("/models/{project}/{model}/{tag}", get(tag).delete(delete_tag))
        .route("/projects/{project}", delete(delete_project))
        .route("/copy", post(copy))
        .route("/cleanup", post(run_cleanup))
        .route("/events", get(events))
        .route("/knocks", get(knocks))
        .route("/jobs", get(list_jobs).post(start_job))
        .route("/jobs/{id}", get(get_job).delete(cancel_job))
        .layer(middleware::from_fn_with_state(app.clone(), check_token));
    Router::new()
        .nest("/admin/v1", api)
        .route("/metrics", get(metrics))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(app)
}

async fn check_token(State(app): Shared, request: Request, next: Next) -> Response {
    let value = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    // Compare hashes: the time taken says nothing about the token, its length included.
    let hash = |s: &str| auth::sha256_hex(s.as_bytes());
    match value.strip_prefix("Bearer ") {
        Some(t) if auth::same(&hash(t), &hash(&app.settings.admin_token)) => next.run(request).await,
        _ => Error(StatusCode::UNAUTHORIZED, "wrong admin token".into()).into_response(),
    }
}

// ---- what is there ----

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub files: u64,
    pub bytes: u64,
    pub disk_total: u64,
    pub disk_free: u64,
    pub uploads: usize,
    pub downloads: usize,
    pub jobs: usize,
    pub projects: Vec<ProjectUse>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectUse {
    pub name: String,
    pub models: usize,
    pub bytes: u64,
}

fn disk(store: &Store) -> (u64, u64) {
    rustix::fs::statvfs(store.root()).map(|s| (s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize)).unwrap_or((0, 0))
}

async fn status(State(app): Shared) -> Reply<Status> {
    let app2 = app.clone();
    let result = blocking(move || -> io::Result<Status> {
        let store = &app2.store;
        let (files, bytes) = store.total_bytes()?;
        let (disk_total, disk_free) = disk(store);
        let mut projects = vec![];
        for name in store.projects()? {
            projects.push(ProjectUse { models: store.models(&name)?.len(), bytes: store.project_bytes(&name)?, name });
        }
        Ok(Status {
            version: crate::VERSION.into(),
            files,
            bytes,
            disk_total,
            disk_free,
            uploads: app2.uploads.count(),
            downloads: app2.cache.downloads(),
            jobs: app2.jobs.running(),
            projects,
        })
    });
    Ok(Json(result.await?))
}

async fn metrics(State(app): Shared) -> Result<String, Error> {
    let app2 = app.clone();
    let (files, bytes, total, free) = blocking(move || -> io::Result<_> {
        let (files, bytes) = app2.store.total_bytes()?;
        let (total, free) = disk(&app2.store);
        Ok((files, bytes, total, free))
    })
    .await?;
    Ok(app.metrics.render(&[
        ("stored_files", "Files in the store", files),
        ("stored_bytes", "Bytes in the store, every file counted once", bytes),
        ("disk_total_bytes", "Size of the disk the store is on", total),
        ("disk_free_bytes", "Free space on that disk", free),
        ("uploads_running", "Pushes in progress", app.uploads.count() as u64),
        ("cache_downloads_running", "Upstream downloads in progress", app.cache.downloads() as u64),
        ("jobs_running", "Ollama servers pulling or pushing on request", app.jobs.running() as u64),
    ]))
}

async fn set_access(State(app): Shared, Json(access): Json<Access>) -> Reply<serde_json::Value> {
    access.check().map_err(Error::bad)?;
    let count = (access.projects.len(), access.clients.len());
    blocking(move || app.set_access(access)).await?;
    Ok(Json(serde_json::json!({"projects": count.0, "clients": count.1})))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelInfo {
    pub project: String,
    pub model: String,
    pub bytes: u64,
    pub pulls: u64,
    pub pulled_at: Option<u64>,
    pub pushed_at: u64,
    pub tags: Vec<TagInfo>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TagInfo {
    pub tag: String,
    pub digest: String,
    /// Size of everything a pull downloads.
    pub size: u64,
    /// How much of that is here: less than `size` in a cache that is still filling.
    pub stored: u64,
    pub pushed_at: u64,
    pub pushed_by: Option<String>,
    pub pulled_at: Option<u64>,
    pub pulls: u64,
    pub family: Option<String>,
    pub parameters: Option<String>,
    pub quantization: Option<String>,
    pub format: Option<String>,
}

/// The part of Ollama's model config people choose by.
#[derive(Deserialize, Default)]
struct Config {
    model_format: Option<String>,
    model_family: Option<String>,
    model_type: Option<String>,
    file_type: Option<String>,
}

fn tag_info(store: &Store, project: &str, model: &str, tag: &str) -> Option<TagInfo> {
    let r = store.tag(project, model, tag)?;
    let hex = names::digest_hex(&r.digest)?;
    let files = store.closure(project, model, hex);
    let mut manifest = store.manifest(project, model, hex).unwrap_or_default();
    if let Some(child) = manifest.manifests.first().and_then(|d| names::digest_hex(&d.digest)) {
        manifest = store.manifest(project, model, child).unwrap_or_default();
    }
    let config: Config = manifest
        .config
        .and_then(|c| store.read_small(project, model, names::digest_hex(&c.digest)?, 1024 * 1024))
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default();
    let some = |s: Option<String>| s.filter(|s| !s.is_empty());
    Some(TagInfo {
        tag: tag.into(),
        size: files.values().sum(),
        stored: files.keys().filter_map(|h| store.linked(project, model, h)).sum(),
        digest: r.digest,
        pushed_at: r.pushed_at,
        pushed_by: r.pushed_by,
        pulled_at: r.pulled_at,
        pulls: r.pulls,
        family: some(config.model_family),
        parameters: some(config.model_type),
        quantization: some(config.file_type),
        format: some(config.model_format),
    })
}

fn model_info(store: &Store, project: &str, model: &str) -> io::Result<Option<ModelInfo>> {
    let mut files = std::collections::BTreeMap::new();
    let mut tags = vec![];
    for t in store.tags(project, model)? {
        let Some(info) = tag_info(store, project, model, &t) else { continue };
        if let Some(hex) = names::digest_hex(&info.digest) {
            files.extend(store.closure(project, model, hex));
        }
        tags.push(info);
    }
    if tags.is_empty() {
        return Ok(None);
    }
    tags.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at).then(a.tag.cmp(&b.tag)));
    Ok(Some(ModelInfo {
        project: project.into(),
        model: model.into(),
        bytes: files.values().sum(),
        pulls: tags.iter().map(|t| t.pulls).sum(),
        pulled_at: tags.iter().filter_map(|t| t.pulled_at).max(),
        pushed_at: tags.iter().map(|t| t.pushed_at).max().unwrap_or(0),
        tags,
    }))
}

async fn models(State(app): Shared) -> Reply<Vec<ModelInfo>> {
    let list = blocking(move || -> io::Result<Vec<ModelInfo>> {
        let mut out = vec![];
        for p in app.store.projects()? {
            for m in app.store.models(&p)? {
                out.extend(model_info(&app.store, &p, &m)?);
            }
        }
        Ok(out)
    });
    Ok(Json(list.await?))
}

fn check_names(project: &str, model: &str, tag: Option<&str>) -> Result<(), Error> {
    let good = names::valid_project(project) && names::valid_model(model) && tag.is_none_or(names::valid_tag);
    if good { Ok(()) } else { Err(Error::bad("invalid name")) }
}

async fn model(State(app): Shared, Path((p, m)): Path<(String, String)>) -> Reply<ModelInfo> {
    check_names(&p, &m, None)?;
    blocking(move || model_info(&app.store, &p, &m)).await?.map(Json).ok_or_else(Error::missing)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TagDetail {
    #[serde(flatten)]
    pub info: TagInfo,
    pub layers: Vec<LayerInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerInfo {
    pub kind: String,
    pub digest: String,
    pub size: u64,
    pub stored: bool,
    /// The content of a template, system prompt, parameters or license.
    pub text: Option<String>,
}

async fn tag(State(app): Shared, Path((p, m, t)): Path<(String, String, String)>) -> Reply<TagDetail> {
    check_names(&p, &m, Some(&t))?;
    let detail = blocking(move || -> Option<TagDetail> {
        let store = &app.store;
        let info = tag_info(store, &p, &m, &t)?;
        let manifest = store.manifest(&p, &m, names::digest_hex(&info.digest)?)?;
        let children = manifest.manifests.iter().filter_map(|d| store.manifest(&p, &m, names::digest_hex(&d.digest)?));
        let mut layers = vec![];
        for one in std::iter::once(manifest.clone()).chain(children) {
            for d in one.files() {
                let Some(hex) = names::digest_hex(&d.digest) else { continue };
                let kind = d.media_type.rsplit('.').next().unwrap_or_default();
                let kind = if d.media_type.contains("container.image") { "config" } else { kind };
                let readable = matches!(kind, "template" | "system" | "params" | "license" | "messages" | "config");
                let text = readable.then(|| store.read_small(&p, &m, hex, 64 * 1024)).flatten();
                layers.push(LayerInfo {
                    kind: kind.into(),
                    digest: d.digest.clone(),
                    size: d.size,
                    stored: store.linked(&p, &m, hex).is_some(),
                    text: text.and_then(|t| String::from_utf8(t).ok()),
                });
            }
        }
        Some(TagDetail { info, layers })
    });
    detail.await.map(Json).ok_or_else(Error::missing)
}

// ---- changes ----

async fn delete_tag(State(app): Shared, Path((p, m, t)): Path<(String, String, String)>) -> Result<StatusCode, Error> {
    check_names(&p, &m, Some(&t))?;
    let (app2, p2, m2, t2) = (app.clone(), p.clone(), m.clone(), t.clone());
    if !blocking(move || app2.store.delete_tag(&p2, &m2, &t2)).await? {
        return Err(Error::missing());
    }
    record(&app, "delete", &p, &m, &t, None, None).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_model(State(app): Shared, Path((p, m)): Path<(String, String)>) -> Result<StatusCode, Error> {
    check_names(&p, &m, None)?;
    let _gate = app.store.gate.write().await;
    let (app2, p2, m2) = (app.clone(), p.clone(), m.clone());
    if !blocking(move || app2.store.delete_model(&p2, &m2)).await? {
        return Err(Error::missing());
    }
    record(&app, "delete", &p, &m, "", None, None).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_project(State(app): Shared, Path(p): Path<String>) -> Result<StatusCode, Error> {
    check_names(&p, "x", None)?;
    let _gate = app.store.gate.write().await;
    let app2 = app.clone();
    blocking(move || -> io::Result<()> {
        for m in app2.store.models(&p)? {
            app2.store.delete_model(&p, &m)?;
        }
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Name {
    pub project: String,
    pub model: String,
    pub tag: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Copy {
    pub from: Name,
    pub to: Name,
    pub by: Option<String>,
}

/// Gives a model another name, for instance from project `test` to `prod`. No data is copied.
async fn copy(State(app): Shared, Json(c): Json<Copy>) -> Result<StatusCode, Error> {
    check_names(&c.from.project, &c.from.model, Some(&c.from.tag))?;
    check_names(&c.to.project, &c.to.model, Some(&c.to.tag))?;
    let target =
        app.access().project(&c.to.project).cloned().ok_or_else(|| Error::bad("the target project does not exist"))?;
    if target.upstream.is_some() {
        return Err(Error::bad("the target project is a cache"));
    }
    let gate = app.store.gate.read().await;
    let app2 = app.clone();
    let to = blocking(move || -> Result<Name, Error> {
        let store = &app2.store;
        let (from, to) = (c.from, c.to);
        let r = store.tag(&from.project, &from.model, &from.tag).ok_or_else(Error::missing)?;
        let hex = names::digest_hex(&r.digest).ok_or_else(Error::missing)?;
        let files = store.closure(&from.project, &from.model, hex);
        if files.keys().any(|h| store.linked(&from.project, &from.model, h).is_none()) {
            return Err(Error::bad("the cache does not have all of this model yet: pull it once first"));
        }
        for h in files.keys() {
            store.link(&to.project, &to.model, h)?;
        }
        if target.quota_bytes.is_some_and(|q| store.project_bytes(&to.project).is_ok_and(|b| b > q)) {
            return Err(Error::bad("the target project would go over its quota"));
        }
        set_tag(&app2, &target, &to.model, &to.tag, &r.digest, c.by).map_err(|e| match e {
            TagError::Immutable => Error::bad("this tag exists and the target project does not let tags change"),
            TagError::Io(e) => e.into(),
        })?;
        Ok(to)
    })
    .await?;
    drop(gate);
    record(&app, "copy", &to.project, &to.model, &to.tag, None, None).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn cleanup(app: &Arc<App>, grace: Duration) -> io::Result<Cleanup> {
    let access = app.access();
    let store = app.store.clone();
    app.uploads.expire(app.settings.gc_grace.max(Duration::from_secs(3600)));
    app.cache.release_idle();
    let _gate = app.store.gate.write().await;
    let done = blocking(move || -> io::Result<Cleanup> {
        for p in access.projects.iter().filter(|p| p.upstream.is_some()) {
            if let Some(days) = p.expire_days {
                let count = cache::expire(&store, &p.name, days)?;
                if count > 0 {
                    tracing::info!("cache {}: forgot {count} models not pulled for {days} days", p.name);
                }
            }
        }
        store.cleanup(grace)
    })
    .await?;
    tracing::info!("cleanup: removed {} files, {} bytes", done.blobs, done.bytes);
    Ok(done)
}

#[derive(Deserialize)]
struct CleanupQuery {
    /// Overrides the grace period, in seconds.
    grace: Option<u64>,
}

async fn run_cleanup(State(app): Shared, Query(q): Query<CleanupQuery>) -> Reply<Cleanup> {
    let grace = q.grace.map_or(app.settings.gc_grace, Duration::from_secs);
    Ok(Json(cleanup(&app, grace).await?))
}

#[derive(Deserialize)]
struct EventsQuery {
    limit: Option<usize>,
}

async fn events(State(app): Shared, Query(q): Query<EventsQuery>) -> Response {
    Json(app.events.latest(q.limit.unwrap_or(100))).into_response()
}

async fn knocks(State(app): Shared) -> Response {
    Json(app.knocks.list(&app.access())).into_response()
}

async fn list_jobs(State(app): Shared) -> Response {
    Json(app.jobs.list()).into_response()
}

async fn start_job(State(app): Shared, Json(r): Json<jobs::Request>) -> Result<(StatusCode, Json<jobs::Job>), Error> {
    app.jobs.start(r).map(|j| (StatusCode::ACCEPTED, Json(j))).map_err(Error::bad)
}

async fn get_job(State(app): Shared, Path(id): Path<String>) -> Reply<jobs::Job> {
    app.jobs.get(&id).map(Json).ok_or_else(Error::missing)
}

async fn cancel_job(State(app): Shared, Path(id): Path<String>) -> Result<StatusCode, Error> {
    if app.jobs.cancel(&id) { Ok(StatusCode::NO_CONTENT) } else { Err(Error::missing()) }
}
