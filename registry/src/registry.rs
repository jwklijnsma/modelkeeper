//! The registry API (/v2/): the part of the OCI distribution spec that Ollama, oras and skopeo
//! use, plus the three things Ollama needs that other registries leave out. See `get_blob`.

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    os::unix::fs::FileExt,
    sync::{Arc, atomic::Ordering::Relaxed},
};

use crate::{
    access::{Client, Decision, Project, Right},
    auth,
    cache::{self, CacheError},
    events::Event,
    names,
    state::App,
    store::{MAX_MANIFEST, Manifest, TagRecord, blocking},
    uploads::UploadError,
};

type Shared = State<Arc<App>>;
type Reply = Result<Response, Failure>;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { "modelkeeper registry\n" }))
        .route("/healthz", get(|| async { "ok" }))
        .route("/v2/", get(version))
        .route("/v2", get(version))
        .route("/v2/token", get(token))
        .route("/v2/_catalog", get(catalog))
        .route("/v2/{project}/{model}/tags/list", get(tags))
        .route("/v2/{project}/{model}/manifests/{reference}", get(get_manifest).put(put_manifest))
        .route("/v2/{project}/{model}/blobs/{digest}", get(get_blob))
        .route("/v2/{project}/{model}/blobs/uploads/", post(start_upload))
        .route("/v2/{project}/{model}/blobs/uploads", post(start_upload))
        .route(
            "/v2/{project}/{model}/blobs/uploads/{id}",
            get(upload_status).patch(upload_part).put(finish_upload).delete(cancel_upload),
        )
        .fallback(|| async { Failure::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such address") })
        .with_state(app)
}

// ---- answers ----

pub struct Failure {
    status: StatusCode,
    code: &'static str,
    message: String,
    challenge: Option<String>,
}

impl Failure {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into(), challenge: None }
    }

    fn denied(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "DENIED", message)
    }

    fn invalid(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        tracing::error!("storage: {e}");
        let full = e.kind() == io::ErrorKind::StorageFull;
        let (status, text) = match full {
            true => (StatusCode::INSUFFICIENT_STORAGE, "the disk of the registry is full"),
            false => (StatusCode::INTERNAL_SERVER_ERROR, "storage error, see the log of the registry"),
        };
        Self::new(status, "UNKNOWN", text)
    }
}

impl From<CacheError> for Failure {
    fn from(e: CacheError) -> Self {
        match e {
            CacheError::NotFound => Self::new(StatusCode::NOT_FOUND, "MANIFEST_UNKNOWN", e.to_string()),
            CacheError::Upstream(_) => Self::new(StatusCode::BAD_GATEWAY, "UNKNOWN", e.to_string()),
            CacheError::Io(m) => io::Error::other(m).into(),
        }
    }
}

impl From<UploadError> for Failure {
    fn from(e: UploadError) -> Self {
        match e {
            UploadError::Range(size) => Self::new(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "BLOB_UPLOAD_INVALID",
                format!("this part does not follow the {size} bytes received so far"),
            ),
            UploadError::Client(m) => Self::invalid("BLOB_UPLOAD_INVALID", format!("the upload broke off: {m}")),
            UploadError::Digest => Self::invalid("DIGEST_INVALID", "the content does not match the digest"),
            UploadError::Io(e) => e.into(),
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = Json(serde_json::json!({"errors": [{"code": self.code, "message": self.message}]}));
        let mut response = (self.status, body).into_response();
        if let Some(c) = self.challenge.and_then(|c| HeaderValue::from_str(&c).ok()) {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, c);
        }
        response
    }
}

// ---- who is asking ----

/// Scheme and host the client used. Ollama wants the login page on exactly the host it is
/// talking to, so this follows the request and not a fixed setting.
fn base(app: &App, headers: &HeaderMap) -> String {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let host = text("host").filter(|h| h.bytes().all(|c| c.is_ascii_alphanumeric() || b".-:[]_".contains(&c)));
    let public = app.settings.public_url.as_deref();
    let Some(host) = host else {
        return public.unwrap_or("http://localhost").to_string();
    };
    if let Some(url) = public
        && url.split_once("://").is_some_and(|(_, h)| h.eq_ignore_ascii_case(host))
    {
        return url.to_string();
    }
    let https = text("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"));
    format!("{}://{host}", if https { "https" } else { "http" })
}

/// The client's address. X-Forwarded-For only counts when a private address (a proxy) sent it.
fn address(peer: SocketAddr, headers: &HeaderMap) -> Option<String> {
    let ip = peer.ip().to_canonical();
    let private = match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local(),
    };
    let forwarded = headers
        .get("x-forwarded-for")
        .filter(|_| private)
        .and_then(|v| v.to_str().ok()?.rsplit(',').next()?.trim().parse::<IpAddr>().ok());
    Some(forwarded.unwrap_or(ip).to_string())
}

fn by_password(app: &App, user: &str, password: &str) -> Option<Client> {
    let hash = auth::sha256_hex(password.as_bytes());
    let access = app.access();
    access
        .clients
        .iter()
        .find(|c| c.name == user && c.token_sha256.as_deref().is_some_and(|t| auth::same(t, &hash)))
        .cloned()
}

fn client(app: &App, headers: &HeaderMap) -> Option<Client> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    if let Some(token) = value.strip_prefix("Bearer ") {
        let id = app.signer.verify_token(token.trim())?;
        return app.access().client(&id).cloned();
    }
    let (user, password) = auth::parse_basic(value.strip_prefix("Basic ")?)?;
    by_password(app, &user, &password)
}

fn authorize(
    app: &App,
    headers: &HeaderMap,
    project: &str,
    model: &str,
    want: Right,
) -> Result<Option<Client>, Failure> {
    if !names::valid_project(project) || !names::valid_model(model) {
        return Err(Failure::invalid("NAME_INVALID", "use <project>/<model>"));
    }
    let client = client(app, headers);
    match app.access().decide(client.as_ref(), project, want) {
        Decision::Allowed => Ok(client),
        Decision::Denied(message) => Err(Failure::denied(message)),
        Decision::LoginNeeded => {
            let base = base(app, headers);
            let service = base.split_once("://").map_or("modelkeeper", |(_, h)| h);
            let scope = if want == Right::Push { "pull,push" } else { "pull" };
            let mut f = Failure::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "log in to use this project");
            f.challenge = Some(format!(
                r#"Bearer realm="{base}/v2/token",service="{service}",scope="repository:{project}/{model}:{scope}""#
            ));
            Err(f)
        }
    }
}

fn project(app: &App, name: &str) -> Result<Project, Failure> {
    let unknown = || Failure::new(StatusCode::NOT_FOUND, "NAME_UNKNOWN", "no such project");
    app.access().project(name).cloned().ok_or_else(unknown)
}

async fn version(State(app): Shared, headers: HeaderMap) -> Reply {
    // `oras login` and `skopeo login` test their password here; Ollama never asks.
    if headers.contains_key(header::AUTHORIZATION) && client(&app, &headers).is_some() {
        return Ok(([("docker-distribution-api-version", "registry/2.0")], Json(serde_json::json!({}))).into_response());
    }
    let mut f = Failure::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "log in");
    let base = base(&app, &headers);
    f.challenge = Some(format!(r#"Bearer realm="{base}/v2/token",service="modelkeeper""#));
    Err(f)
}

#[derive(Deserialize)]
struct TokenQuery {
    ts: Option<u64>,
}

async fn token(
    State(app): Shared,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<TokenQuery>,
    uri: Uri,
    headers: HeaderMap,
) -> Reply {
    let refused = |message: String| {
        app.metrics.logins_failed.fetch_add(1, Relaxed);
        Failure::denied(message)
    };
    let value = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let id = if let Some(basic) = value.strip_prefix("Basic ") {
        let found = auth::parse_basic(basic).and_then(|(user, password)| by_password(&app, &user, &password));
        found.ok_or_else(|| refused("wrong client name or token".into()))?.id
    } else {
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or_default();
        // Behind a TLS proxy the client signed https; the signature tells which one it was.
        let urls = ["https", "http"].map(|s| format!("{s}://{host}{path}"));
        let key = auth::verify_ollama(value, &urls, query.ts)
            .ok_or_else(|| refused("invalid login (is the clock of this server right?)".into()))?;
        let access = app.access();
        match access.clients.iter().find(|c| c.public_key.as_deref() == Some(&key)) {
            Some(c) => c.id.clone(),
            None => {
                app.knocks.add(&key, address(peer, &headers));
                let print = auth::fingerprint(&key);
                return Err(refused(format!(
                    "this server is not known yet: approve key {print} in modelkeeper under Clients"
                )));
            }
        }
    };
    let token = app.signer.token(&id);
    let body = serde_json::json!({"token": token, "access_token": token, "expires_in": auth::TOKEN_TTL});
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response())
}

async fn catalog(State(app): Shared, headers: HeaderMap) -> Reply {
    let client = client(&app, &headers);
    let access = app.access();
    let readable: Vec<_> = access
        .projects
        .iter()
        .filter(|p| access.decide(client.as_ref(), &p.name, Right::Pull) == Decision::Allowed)
        .map(|p| p.name.clone())
        .collect();
    let store = app.store.clone();
    let names = blocking(move || -> io::Result<Vec<String>> {
        let mut out = vec![];
        for p in readable {
            out.extend(store.models(&p)?.into_iter().map(|m| format!("{p}/{m}")));
        }
        Ok(out)
    })
    .await?;
    Ok(Json(serde_json::json!({"repositories": names})).into_response())
}

async fn tags(State(app): Shared, Path((p, m)): Path<(String, String)>, headers: HeaderMap) -> Reply {
    authorize(&app, &headers, &p, &m, Right::Pull)?;
    let (store, name) = (app.store.clone(), format!("{p}/{m}"));
    let tags = blocking(move || store.tags(&p, &m)).await?;
    if tags.is_empty() {
        return Err(Failure::new(StatusCode::NOT_FOUND, "NAME_UNKNOWN", "no such model"));
    }
    Ok(Json(serde_json::json!({"name": name, "tags": tags})).into_response())
}

// ---- manifests ----

async fn get_manifest(
    State(app): Shared,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    Path((p, m, reference)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Reply {
    let client = authorize(&app, &headers, &p, &m, Right::Pull)?;
    let project = project(&app, &p)?;
    let unknown = || Failure::new(StatusCode::NOT_FOUND, "MANIFEST_UNKNOWN", "no such model or tag");
    let by_tag = !reference.contains(':');
    let digest = if by_tag {
        if !names::valid_tag(&reference) {
            return Err(Failure::invalid("TAG_INVALID", "invalid tag"));
        }
        match &project.upstream {
            Some(up) => app.cache.tag(up, &p, &m, &reference, project.refresh_secs).await?.digest,
            None => app.store.tag(&p, &m, &reference).ok_or_else(unknown)?.digest,
        }
    } else {
        reference.clone()
    };
    let hex =
        names::digest_hex(&digest).ok_or_else(|| Failure::invalid("DIGEST_INVALID", "invalid digest"))?.to_string();
    let (store, p2, m2) = (app.store.clone(), p.clone(), m.clone());
    let data = blocking(move || store.read_small(&p2, &m2, &hex, MAX_MANIFEST)).await.ok_or_else(unknown)?;
    let media_type = Manifest::parse(&data).map_err(|_| unknown())?.media_type;
    let media_type = match media_type.as_str() {
        "" => "application/vnd.docker.distribution.manifest.v2+json",
        t => t,
    };
    let head = method == Method::HEAD;
    if by_tag && !head {
        let now = auth::now();
        let (store, p2, m2, t2) = (app.store.clone(), p.clone(), m.clone(), reference.clone());
        blocking(move || {
            // Deleted in the meantime: then there is nothing to count.
            let _ = store.update_tag(&p2, &m2, &t2, |old| match old {
                Some(r) => Ok(TagRecord { pulled_at: Some(now), pulls: r.pulls + 1, ..r }),
                None => Err(io::Error::from(io::ErrorKind::NotFound)),
            });
        })
        .await;
        app.metrics.pulls.fetch_add(1, Relaxed);
        record(&app, "pull", &p, &m, &reference, client, address(peer, &headers)).await;
    }
    let mut response = Response::new(if head { Body::empty() } else { Body::from(data.clone()) });
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(media_type).map_err(|_| unknown())?);
    h.insert(header::CONTENT_LENGTH, data.len().into());
    h.insert("docker-content-digest", HeaderValue::from_str(&digest).map_err(|_| unknown())?);
    Ok(response)
}

pub async fn record(
    app: &Arc<App>,
    action: &str,
    p: &str,
    m: &str,
    tag: &str,
    client: Option<Client>,
    ip: Option<String>,
) {
    let event = Event {
        at: auth::now(),
        action: action.into(),
        project: p.into(),
        model: m.into(),
        tag: tag.into(),
        client: client.map(|c| c.name),
        ip,
    };
    let app = app.clone();
    blocking(move || app.events.add(event)).await;
}

pub enum TagError {
    Immutable,
    Io(io::Error),
}

impl From<io::Error> for TagError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Points a tag at a manifest, unless the project does not let tags change.
pub fn set_tag(
    app: &App,
    project: &Project,
    model: &str,
    tag: &str,
    digest: &str,
    by: Option<String>,
) -> Result<(), TagError> {
    app.store
        .update_tag(&project.name, model, tag, |old| match old {
            Some(old) if project.immutable_tags && old.digest != digest => Err(TagError::Immutable),
            Some(old) if old.digest == digest => Ok(old),
            old => Ok(TagRecord {
                digest: digest.into(),
                pushed_at: auth::now(),
                pushed_by: by,
                ..old.unwrap_or_default()
            }),
        })
        .map(|_| ())
}

async fn put_manifest(
    State(app): Shared,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((p, m, reference)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    let client = authorize(&app, &headers, &p, &m, Right::Push)?;
    let project = project(&app, &p)?;
    let data = axum::body::to_bytes(body, MAX_MANIFEST)
        .await
        .map_err(|_| Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "SIZE_INVALID", "the manifest is too large"))?;
    let manifest = Manifest::parse(&data).map_err(|e| Failure::invalid("MANIFEST_INVALID", e))?;
    let digest = format!("sha256:{}", auth::sha256_hex(&data));
    let tag = match reference.contains(':') {
        true if reference != digest => {
            return Err(Failure::invalid("DIGEST_INVALID", "the manifest does not match the digest"));
        }
        true => None,
        false if !names::valid_tag(&reference) => return Err(Failure::invalid("TAG_INVALID", "invalid tag")),
        false => Some(reference.clone()),
    };

    let gate = app.store.gate.read().await;
    let (app2, m2, tag2, digest2) = (app.clone(), m.clone(), tag.clone(), digest.clone());
    let by = client.as_ref().map(|c| c.name.clone());
    blocking(move || -> Result<(), Failure> {
        let (store, p) = (&app2.store, &project.name);
        for d in manifest.files().chain(&manifest.manifests) {
            if names::digest_hex(&d.digest).and_then(|h| store.linked(p, &m2, h)).is_none() {
                return Err(Failure::invalid("MANIFEST_BLOB_UNKNOWN", format!("{} was not uploaded", d.digest)));
            }
        }
        if let Some(quota) = project.quota_bytes
            && store.project_bytes(p)? > quota
        {
            return Err(Failure::denied(format!("project {p} is over its quota of {} GB", quota / 1_000_000_000)));
        }
        store.put_small(p, &m2, &data)?;
        let Some(tag) = tag2 else { return Ok(()) };
        set_tag(&app2, &project, &m2, &tag, &digest2, by).map_err(|e| match e {
            TagError::Immutable => {
                Failure::denied(format!("tag {tag} exists and project {p} does not let tags change"))
            }
            TagError::Io(e) => e.into(),
        })
    })
    .await?;
    drop(gate);
    if let Some(tag) = &tag {
        app.metrics.pushes.fetch_add(1, Relaxed);
        record(&app, "push", &p, &m, tag, client, address(peer, &headers)).await;
    }
    let location = format!("{}/v2/{p}/{m}/manifests/{digest}", base(&app, &headers));
    Ok((StatusCode::CREATED, [("location", location), ("docker-content-digest", digest)]).into_response())
}

// ---- blobs ----

#[derive(Deserialize)]
struct BlobQuery {
    mk_exp: Option<u64>,
    mk_sig: Option<String>,
}

/// `bytes=a-b` as a half-open range. None: send everything. Err: cannot be satisfied.
fn parse_range(value: Option<&str>, size: u64) -> Result<Option<std::ops::Range<u64>>, ()> {
    let Some(spec) = value.and_then(|v| v.strip_prefix("bytes=")) else { return Ok(None) };
    let Some((from, to)) = spec.split_once('-').filter(|_| !spec.contains(',')) else { return Ok(None) };
    let range = match (from.parse::<u64>(), to.parse::<u64>()) {
        (Ok(a), Ok(b)) if a <= b => a..b.saturating_add(1).min(size),
        (Ok(a), Err(_)) if to.is_empty() => a..size,
        (Err(_), Ok(n)) if from.is_empty() && n > 0 => size.saturating_sub(n)..size,
        _ => return Ok(None),
    };
    if range.start < range.end { Ok(Some(range)) } else { Err(()) }
}

fn read_file(file: std::fs::File, range: std::ops::Range<u64>) -> impl Stream<Item = io::Result<Bytes>> + Send {
    const STEP: u64 = 1024 * 1024;
    let file = Arc::new(file);
    stream::try_unfold(range, move |range| {
        let file = file.clone();
        async move {
            if range.start >= range.end {
                return Ok(None);
            }
            let stop = (range.start + STEP).min(range.end);
            let start = range.start;
            let data = blocking(move || -> io::Result<Bytes> {
                let mut buffer = vec![0; (stop - start) as usize];
                file.read_exact_at(&mut buffer, start)?;
                Ok(buffer.into())
            })
            .await?;
            Ok(Some((data, stop..range.end)))
        }
    })
}

/// Serves a model file. Ollama (server/download.go) is particular here:
///
///  - it asks for the file once and wants a Location header in the answer, also on a 200;
///  - it then fetches the parts from that Location in parallel, without its token.
///
/// So the answer carries a Location that points back here and is signed for this one file. It
/// is relative, which keeps scheme and host right behind any proxy.
async fn get_blob(
    State(app): Shared,
    method: Method,
    Path((p, m, digest)): Path<(String, String, String)>,
    Query(query): Query<BlobQuery>,
    headers: HeaderMap,
) -> Reply {
    let unknown = || Failure::new(StatusCode::NOT_FOUND, "BLOB_UNKNOWN", "this model has no such file");
    let hex =
        names::digest_hex(&digest).ok_or_else(|| Failure::invalid("DIGEST_INVALID", "invalid digest"))?.to_string();
    let signed = match (query.mk_exp, &query.mk_sig) {
        (Some(exp), Some(sig)) => {
            names::valid_project(&p) && names::valid_model(&m) && app.signer.verify_link(&p, &m, &hex, exp, sig)
        }
        _ => false,
    };
    if !signed {
        authorize(&app, &headers, &p, &m, Right::Pull)?;
    }
    let project = project(&app, &p)?;
    let head = method == Method::HEAD;

    let mut size = app.store.linked(&p, &m, &hex);
    let mut cached = size.is_some();
    if cached && head {
        // A push skips files that are here already: keep this one until its manifest arrives.
        let _gate = app.store.gate.read().await;
        app.store.link(&p, &m, &hex)?;
    }
    if size.is_none() && project.upstream.is_some() {
        size = cache::known(&app.store, &p, &m, &digest);
    }
    let size = size.ok_or_else(unknown)?;
    let wanted = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let Ok(range) = parse_range(wanted, size) else {
        let mut r =
            Failure::new(StatusCode::RANGE_NOT_SATISFIABLE, "UNSUPPORTED", "range outside the file").into_response();
        r.headers_mut().insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{size}")).unwrap());
        return Ok(r);
    };
    let partial = range.is_some() && !head;
    let range = range.filter(|_| partial).unwrap_or(0..size);

    let body = if head {
        Body::empty()
    } else {
        let mut upstream = None;
        if let Some(up) = project.upstream.as_ref().filter(|_| !cached) {
            upstream = app.cache.read(up, &p, &m, &hex, size, range.clone()).await?;
            cached = upstream.is_none();
        }
        if project.upstream.is_some() {
            let counter = if cached { &app.metrics.cache_hits } else { &app.metrics.cache_misses };
            counter.fetch_add(1, Relaxed);
        }
        let stream = match upstream {
            Some(s) => s.left_stream(),
            None => read_file(std::fs::File::open(app.store.blob_path(&hex))?, range.clone()).right_stream(),
        };
        let metrics = app.metrics.clone();
        Body::from_stream(stream.inspect_ok(move |d| {
            metrics.sent_bytes.fetch_add(d.len() as u64, Relaxed);
        }))
    };

    let mut response = Response::new(body);
    if partial {
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    let link = format!("/v2/{p}/{m}/blobs/{digest}?{}", app.signer.link(&p, &m, &hex));
    let h = response.headers_mut();
    let text = |s: &str| HeaderValue::from_str(s).map_err(|_| unknown());
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::CONTENT_LENGTH, (range.end - range.start).into());
    h.insert("docker-content-digest", text(&digest)?);
    if partial {
        h.insert(header::CONTENT_RANGE, text(&format!("bytes {}-{}/{size}", range.start, range.end - 1))?);
    } else {
        h.insert(header::LOCATION, text(&link)?);
    }
    Ok(response)
}

// ---- pushes ----

#[derive(Deserialize)]
struct UploadQuery {
    digest: Option<String>,
    mount: Option<String>,
    from: Option<String>,
}

fn hex_of(digest: &str) -> Result<String, Failure> {
    names::digest_hex(digest).map(str::to_string).ok_or_else(|| Failure::invalid("DIGEST_INVALID", "invalid digest"))
}

/// Ollama does not accept a relative Location here, unlike for downloads.
fn upload_reply(app: &App, headers: &HeaderMap, status: StatusCode, p: &str, m: &str, id: &str, size: u64) -> Response {
    let location = format!("{}/v2/{p}/{m}/blobs/uploads/{id}", base(app, headers));
    let range = format!("0-{}", size.saturating_sub(1));
    (status, [("location", location), ("docker-upload-uuid", id.to_string()), ("range", range)]).into_response()
}

fn created(app: &App, headers: &HeaderMap, p: &str, m: &str, hex: &str) -> Response {
    let location = format!("{}/v2/{p}/{m}/blobs/sha256:{hex}", base(app, headers));
    (StatusCode::CREATED, [("location", location), ("docker-content-digest", format!("sha256:{hex}"))]).into_response()
}

async fn start_upload(
    State(app): Shared,
    Path((p, m)): Path<(String, String)>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    let client = authorize(&app, &headers, &p, &m, Right::Push)?;
    let project = project(&app, &p)?;
    if let Some(quota) = project.quota_bytes {
        let (store, p) = (app.store.clone(), p.clone());
        if blocking(move || store.project_bytes(&p)).await? >= quota {
            let gb = quota / 1_000_000_000;
            return Err(Failure::denied(format!("project {} is over its quota of {gb} GB", project.name)));
        }
    }
    // The file may be here under another model the client can read: then link it.
    if let (Some(digest), Some(from)) = (&query.mount, &query.from) {
        let hex = hex_of(digest)?;
        if let Some((fp, fm)) = from.split_once('/')
            && authorize(&app, &headers, fp, fm, Right::Pull).is_ok()
        {
            let _gate = app.store.gate.read().await;
            if app.store.linked(fp, fm, &hex).is_some() {
                app.store.link(&p, &m, &hex)?;
                return Ok(created(&app, &headers, &p, &m, &hex));
            }
        }
    }
    if let Some(digest) = &query.digest {
        let hex = hex_of(digest)?;
        let _gate = app.store.gate.read().await;
        if app.store.linked(&p, &m, &hex).is_some() {
            app.store.link(&p, &m, &hex)?;
            return Ok(created(&app, &headers, &p, &m, &hex));
        }
    }
    let id = app.uploads.start(&app.store, &p, &m)?;
    tracing::debug!("upload {id} for {p}/{m} by {:?}", client.map(|c| c.name));
    let length = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if let Some(digest) = query.digest.filter(|_| length.is_some_and(|l| l > 0)) {
        return finish(&app, &headers, &p, &m, &id, &digest, body).await;
    }
    Ok(upload_reply(&app, &headers, StatusCode::ACCEPTED, &p, &m, &id, 0))
}

fn no_upload() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "BLOB_UPLOAD_UNKNOWN", "this upload is gone; push again")
}

async fn upload_status(
    State(app): Shared,
    Path((p, m, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Reply {
    authorize(&app, &headers, &p, &m, Right::Push)?;
    let size = app.uploads.get(&id, &p, &m).ok_or_else(no_upload)?.size().await;
    Ok(upload_reply(&app, &headers, StatusCode::NO_CONTENT, &p, &m, &id, size))
}

fn counted(app: &Arc<App>, body: Body) -> impl Stream<Item = Result<Bytes, axum::Error>> + Unpin + use<> {
    let metrics = app.metrics.clone();
    body.into_data_stream().inspect_ok(move |d| {
        metrics.received_bytes.fetch_add(d.len() as u64, Relaxed);
    })
}

async fn upload_part(
    State(app): Shared,
    Path((p, m, id)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    authorize(&app, &headers, &p, &m, Right::Push)?;
    let upload = app.uploads.get(&id, &p, &m).ok_or_else(no_upload)?;
    let start = match headers.get(header::CONTENT_RANGE).map(|v| v.to_str().unwrap_or_default()) {
        None => None,
        Some(range) => {
            let first = range.trim_start_matches("bytes ").split('-').next().and_then(|s| s.parse().ok());
            Some(first.ok_or_else(|| Failure::invalid("BLOB_UPLOAD_INVALID", "cannot read Content-Range"))?)
        }
    };
    let size = upload.append(start, counted(&app, body)).await?;
    Ok(upload_reply(&app, &headers, StatusCode::ACCEPTED, &p, &m, &id, size))
}

async fn finish_upload(
    State(app): Shared,
    Path((p, m, id)): Path<(String, String, String)>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Reply {
    authorize(&app, &headers, &p, &m, Right::Push)?;
    let digest = query.digest.ok_or_else(|| Failure::invalid("DIGEST_INVALID", "digest is missing"))?;
    finish(&app, &headers, &p, &m, &id, &digest, body).await
}

async fn finish(app: &Arc<App>, headers: &HeaderMap, p: &str, m: &str, id: &str, digest: &str, body: Body) -> Reply {
    let hex = hex_of(digest)?;
    let Some(upload) = app.uploads.get(id, p, m) else {
        // The first answer got lost and the client asks again.
        return match app.store.linked(p, m, &hex) {
            Some(_) => Ok(created(app, headers, p, m, &hex)),
            None => Err(no_upload()),
        };
    };
    upload.append(None, counted(app, body)).await?;
    let result = upload.finish(&app.store, &hex).await;
    if matches!(result, Ok(_) | Err(UploadError::Digest)) {
        app.uploads.drop_upload(id);
    }
    result?;
    Ok(created(app, headers, p, m, &hex))
}

async fn cancel_upload(
    State(app): Shared,
    Path((p, m, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Reply {
    authorize(&app, &headers, &p, &m, Right::Push)?;
    app.uploads.get(&id, &p, &m).ok_or_else(no_upload)?;
    app.uploads.drop_upload(&id);
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range(None, 10), Ok(None));
        assert_eq!(parse_range(Some("bytes=0-4"), 10), Ok(Some(0..5)));
        assert_eq!(parse_range(Some("bytes=5-"), 10), Ok(Some(5..10)));
        assert_eq!(parse_range(Some("bytes=5-99"), 10), Ok(Some(5..10)));
        assert_eq!(parse_range(Some("bytes=-3"), 10), Ok(Some(7..10)));
        assert_eq!(parse_range(Some("bytes=10-"), 10), Err(()));
        assert_eq!(parse_range(Some("bytes=0-1,3-4"), 10), Ok(None));
        assert_eq!(parse_range(Some("bytes=0-18446744073709551615"), 10), Ok(Some(0..10)));
        assert_eq!(parse_range(Some("bytes=0-"), 0), Err(()));
    }
}
