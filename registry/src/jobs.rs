//! Work on the Ollama servers: "download this model from the registry" and "push that model to
//! the registry". Ollama does the transfer itself; we start it and follow its progress.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::auth;

const KEEP: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The server pulls `model` from the registry.
    Pull,
    /// The server copies its own `source` to `model` and pushes that to the registry.
    Push,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub kind: Kind,
    /// Address of the Ollama server, e.g. http://192.168.1.20:11434
    pub server: String,
    /// Full name in the registry, e.g. models.lan:5000/team/assistant:v2
    pub model: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub insecure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: Kind,
    pub server: String,
    pub model: String,
    pub state: State,
    pub status: String,
    pub completed: u64,
    pub total: u64,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

type Table = Arc<Mutex<HashMap<String, (Job, Option<tokio::task::AbortHandle>)>>>;

pub struct Jobs {
    http: reqwest::Client,
    table: Table,
}

#[derive(Deserialize)]
struct Progress {
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    total: u64,
    #[serde(default)]
    completed: u64,
}

impl Jobs {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http, table: Default::default() }
    }

    pub fn start(&self, request: Request) -> Result<Job, String> {
        if !(request.server.starts_with("http://") || request.server.starts_with("https://")) {
            return Err("server must be a http(s) URL".into());
        }
        if request.kind == Kind::Push && request.source.is_none() {
            return Err("source is needed for a push".into());
        }
        let mut random = [0u8; 12];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let job = Job {
            id: hex::encode(random),
            kind: request.kind,
            server: request.server.trim_end_matches('/').into(),
            model: request.model.clone(),
            state: State::Running,
            status: "starting".into(),
            completed: 0,
            total: 0,
            started_at: auth::now(),
            finished_at: None,
        };
        let mut table = self.table.lock().unwrap();
        if table.values().any(|(j, _)| j.state == State::Running && j.server == job.server && j.model == job.model) {
            return Err("this server is already working on this model".into());
        }
        while table.len() >= KEEP {
            let oldest = table.values().filter(|(j, _)| j.state != State::Running).min_by_key(|(j, _)| j.started_at);
            let Some(id) = oldest.map(|(j, _)| j.id.clone()) else {
                return Err("too many jobs are running".into());
            };
            table.remove(&id);
        }
        table.insert(job.id.clone(), (job.clone(), None));
        let (http, shared, id) = (self.http.clone(), self.table.clone(), job.id.clone());
        let handle = tokio::spawn(async move {
            let result = run(&http, &shared, &id, &request).await;
            update(&shared, &id, |j| {
                j.finished_at = Some(auth::now());
                match result {
                    Ok(()) => {
                        j.state = State::Done;
                        j.status = "success".into();
                        j.completed = j.total;
                    }
                    Err(e) => {
                        j.state = State::Failed;
                        j.status = e;
                    }
                }
            });
        });
        if let Some(entry) = table.get_mut(&job.id) {
            entry.1 = Some(handle.abort_handle());
        }
        Ok(job)
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.table.lock().unwrap().get(id).map(|(j, _)| j.clone())
    }

    /// Newest first.
    pub fn list(&self) -> Vec<Job> {
        let mut jobs: Vec<_> = self.table.lock().unwrap().values().map(|(j, _)| j.clone()).collect();
        jobs.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(b.id.cmp(&a.id)));
        jobs
    }

    pub fn running(&self) -> usize {
        self.table.lock().unwrap().values().filter(|(j, _)| j.state == State::Running).count()
    }

    /// Ollama stops a transfer when the request that started it goes away.
    pub fn cancel(&self, id: &str) -> bool {
        let mut table = self.table.lock().unwrap();
        let Some((job, handle)) = table.get_mut(id).filter(|(j, _)| j.state == State::Running) else { return false };
        if let Some(h) = handle {
            h.abort();
        }
        job.state = State::Cancelled;
        job.status = "cancelled".into();
        job.finished_at = Some(auth::now());
        true
    }
}

fn update(table: &Table, id: &str, change: impl FnOnce(&mut Job)) {
    if let Some((job, _)) = table.lock().unwrap().get_mut(id)
        && job.state == State::Running
    {
        change(job);
    }
}

async fn failure(response: reqwest::Response) -> String {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let message =
        serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| Some(v.get("error")?.as_str()?.to_string()));
    message.unwrap_or_else(|| format!("the Ollama server answered HTTP {status}"))
}

async fn run(http: &reqwest::Client, table: &Table, id: &str, r: &Request) -> Result<(), String> {
    let server = r.server.trim_end_matches('/');
    let lost = |e: reqwest::Error| {
        if e.is_connect() {
            "cannot connect to the Ollama server".to_string()
        } else {
            format!("lost the Ollama server: {}", e.without_url())
        }
    };
    if let (Kind::Push, Some(source)) = (r.kind, &r.source) {
        let body = serde_json::json!({"source": source, "destination": r.model});
        let response = http
            .post(format!("{server}/api/copy"))
            .json(&body)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(lost)?;
        if !response.status().is_success() {
            return Err(failure(response).await);
        }
    }
    let action = if r.kind == Kind::Pull { "pull" } else { "push" };
    let body = serde_json::json!({"model": r.model, "insecure": r.insecure, "stream": true});
    let response = http.post(format!("{server}/api/{action}")).json(&body).send().await.map_err(lost)?;
    if !response.status().is_success() {
        return Err(failure(response).await);
    }
    let mut files: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut buffer: Vec<u8> = vec![];
    let mut success = false;
    let mut stream = response.bytes_stream();
    // Ollama reports many times a second while it is busy, but may be silent while it checks a
    // large file.
    while let Some(piece) = tokio::time::timeout(Duration::from_secs(1800), stream.next())
        .await
        .map_err(|_| "no news from the Ollama server for 30 minutes".to_string())?
    {
        buffer.extend_from_slice(&piece.map_err(lost)?);
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=end).collect();
            let Ok(p) = serde_json::from_slice::<Progress>(&line) else { continue };
            if let Some(e) = p.error {
                return Err(e);
            }
            success |= p.status == "success";
            if !p.digest.is_empty() {
                files.insert(p.digest, (p.completed.min(p.total), p.total));
            }
            let (completed, total) = files.values().fold((0, 0), |s, f| (s.0 + f.0, s.1 + f.1));
            update(table, id, |j| {
                j.status = p.status;
                j.completed = completed;
                j.total = total;
            });
        }
        if buffer.len() > 1024 * 1024 {
            return Err("the Ollama server sent something unexpected".into());
        }
    }
    if success { Ok(()) } else { Err("the Ollama server stopped before it was done".into()) }
}
