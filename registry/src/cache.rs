//! Pull-through cache. The first pull of a model streams it from the upstream and keeps a copy;
//! everyone after that, and everyone who pulls at the same moment, gets it from here.
//!
//! Ollama downloads a file in up to 16 parts at once. A file is therefore fetched in chunks of
//! 4 MB, each exactly once: whoever needs a chunk first fetches it and the others wait for it.
//! Finished chunks are remembered on disk, so a broken download continues where it was, also
//! after a restart. A complete file is checked against its digest before it joins the store.

use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::FileExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::OnceCell;

use crate::{
    access::Upstream,
    auth,
    metrics::Metrics,
    names,
    store::{Descriptor, MAX_MANIFEST, Manifest, Store, TagRecord, blocking},
};

pub const CHUNK: u64 = 4 * 1024 * 1024;
const ACCEPT: &str = "application/vnd.ollama.manifest.list.v2+json, \
    application/vnd.docker.distribution.manifest.v2+json, application/vnd.oci.image.manifest.v1+json";

pub struct Cache {
    http: reqwest::Client,
    store: Arc<Store>,
    metrics: Arc<Metrics>,
    running: Mutex<HashMap<String, Arc<Partial>>>,
}

struct Partial {
    hex: String,
    size: u64,
    url: String,
    /// Where the upstream sent us last (its storage), to skip the redirect for the next chunk.
    direct: Mutex<Option<String>>,
    file: fs::File,
    map: fs::File,
    path: PathBuf,
    map_path: PathBuf,
    chunks: Vec<OnceCell<()>>,
    missing: AtomicUsize,
    finishing: AtomicBool,
    /// Models waiting for this file.
    wanted_by: Mutex<Vec<(String, String)>>,
}

#[derive(Debug, Clone)]
pub enum CacheError {
    NotFound,
    Upstream(String),
    Io(String),
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "the upstream does not have this model"),
            Self::Upstream(e) => write!(f, "upstream: {e}"),
            Self::Io(e) => write!(f, "storage: {e}"),
        }
    }
}

impl From<io::Error> for CacheError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<reqwest::Error> for CacheError {
    fn from(e: reqwest::Error) -> Self {
        // without_url: links to the upstream's storage are signed and do not belong in a log.
        let mut text = e.to_string();
        if let Some(url) = e.url() {
            text = text.replace(url.as_str(), url.host_str().unwrap_or("upstream"));
        }
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            text = format!("{text}: {s}");
            source = s.source();
        }
        Self::Upstream(text)
    }
}

impl Cache {
    pub fn new(http: reqwest::Client, store: Arc<Store>, metrics: Arc<Metrics>) -> Self {
        Self { http, store, metrics, running: Default::default() }
    }

    fn url(up: &Upstream, model: &str, rest: &str) -> String {
        format!("{}/v2/{}/{model}/{rest}", up.url.trim_end_matches('/'), up.namespace)
    }

    /// The tag, from the cache or newer. When the upstream cannot be reached, what we have.
    pub async fn tag(
        &self,
        up: &Upstream,
        project: &str,
        model: &str,
        tag: &str,
        refresh: u64,
    ) -> Result<TagRecord, CacheError> {
        let known = self.store.tag(project, model, tag);
        if let Some(r) = &known
            && auth::now().saturating_sub(r.checked_at) < refresh
        {
            return Ok(r.clone());
        }
        match self.fetch_tag(up, project, model, tag).await {
            Ok(r) => Ok(r),
            Err(e) => match known {
                Some(r) => {
                    tracing::warn!("{project}/{model}:{tag}: {e}; serving the cached version");
                    Ok(r)
                }
                None => Err(e),
            },
        }
    }

    async fn fetch_tag(&self, up: &Upstream, project: &str, model: &str, tag: &str) -> Result<TagRecord, CacheError> {
        let response = self
            .http
            .get(Self::url(up, model, &format!("manifests/{tag}")))
            .header(header::ACCEPT, ACCEPT)
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        let data = small_body(response).await?;
        let manifest = Manifest::parse(&data).map_err(CacheError::Upstream)?;

        let _gate = self.store.gate.read().await;
        let mut wanted: Vec<Descriptor> = manifest.files().cloned().collect();
        // The manifests in a list are small files without a size; get them now to learn what
        // they need.
        for child in &manifest.manifests {
            let response = self
                .http
                .get(Self::url(up, model, &format!("blobs/{}", child.digest)))
                .timeout(Duration::from_secs(30))
                .send()
                .await?;
            let data = small_body(response).await?;
            if format!("sha256:{}", auth::sha256_hex(&data)) != child.digest {
                return Err(CacheError::Upstream(format!("{} does not match its digest", child.digest)));
            }
            wanted.extend(Manifest::parse(&data).map_err(CacheError::Upstream)?.files().cloned());
            self.store.put_small(project, model, &data)?;
        }
        for d in &wanted {
            self.store.set_ref(project, model, d)?;
        }
        let hex = self.store.put_small(project, model, &data)?;
        let digest = format!("sha256:{hex}");
        self.store.update_tag(project, model, tag, |old| {
            let mut r = old.unwrap_or_default();
            if r.digest != digest {
                r.pushed_at = auth::now();
                r.pushed_by = Some("cache".into());
            }
            r.digest = digest;
            r.checked_at = auth::now();
            Ok(r)
        })
    }

    /// Bytes `start..end` of a file the upstream has. None: the file is in the store by now.
    pub async fn read(
        self: &Arc<Self>,
        up: &Upstream,
        project: &str,
        model: &str,
        hex: &str,
        size: u64,
        range: std::ops::Range<u64>,
    ) -> Result<Option<impl Stream<Item = Result<Bytes, io::Error>> + Send + use<>>, CacheError> {
        let url = Self::url(up, model, &format!("blobs/sha256:{hex}"));
        let part = {
            let _gate = self.store.gate.read().await;
            self.open(url, project, model, hex, size)?
        };
        let Some(part) = part else { return Ok(None) };
        if size == 0 {
            self.finish_if_complete(&part);
        } else if range.start < range.end {
            // Report a missing or refused file as an error, not as a broken download.
            self.chunk(&part, range.start / CHUNK).await?;
        }
        let cache = self.clone();
        Ok(Some(stream::try_unfold(range, move |range| {
            let (cache, part) = (cache.clone(), part.clone());
            async move {
                if range.start >= range.end {
                    return Ok(None);
                }
                let index = range.start / CHUNK;
                let stop = ((index + 1) * CHUNK).min(range.end);
                if stop < range.end {
                    // Fetch the next chunk while this one is on its way to the client.
                    let (cache, part) = (cache.clone(), part.clone());
                    tokio::spawn(async move { cache.chunk(&part, index + 1).await });
                }
                cache.chunk(&part, index).await.map_err(|e| io::Error::other(e.to_string()))?;
                let start = range.start;
                let data = blocking(move || -> io::Result<Bytes> {
                    let mut buffer = vec![0; (stop - start) as usize];
                    part.file.read_exact_at(&mut buffer, start)?;
                    Ok(buffer.into())
                })
                .await?;
                Ok(Some((data, stop..range.end)))
            }
        })))
    }

    fn open(&self, url: String, project: &str, model: &str, hex: &str, size: u64) -> io::Result<Option<Arc<Partial>>> {
        let mut running = self.running.lock().unwrap();
        let me = (project.to_string(), model.to_string());
        if let Some(p) = running.get(hex).filter(|p| p.size == size) {
            let mut wanted = p.wanted_by.lock().unwrap();
            if !wanted.contains(&me) {
                wanted.push(me);
            }
            return Ok(Some(p.clone()));
        }
        // Finished a moment ago, or here because another project has the same file.
        if self.store.blob_size(hex) == Some(size) {
            self.store.link(project, model, hex)?;
            return Ok(None);
        }
        let path = self.store.partial_path(hex);
        let map_path = path.with_extension("map");
        let count = size.div_ceil(CHUNK) as usize;
        let options = || {
            let mut o = fs::OpenOptions::new();
            o.read(true).write(true).create(true).truncate(false);
            o
        };
        let file = options().open(&path)?;
        let map = options().open(&map_path)?;
        // The map belongs to this file only when both have the expected size.
        let mut done = vec![0u8; count];
        if file.metadata()?.len() == size && map.metadata()?.len() == count as u64 {
            map.read_exact_at(&mut done, 0)?;
        } else {
            map.set_len(0)?;
            map.set_len(count as u64)?;
            file.set_len(size)?;
        }
        let part = Arc::new(Partial {
            hex: hex.into(),
            size,
            url,
            direct: Mutex::new(None),
            file,
            map,
            path,
            map_path,
            missing: AtomicUsize::new(done.iter().filter(|d| **d != 1).count()),
            chunks: done.iter().map(|d| if *d == 1 { OnceCell::new_with(Some(())) } else { OnceCell::new() }).collect(),
            finishing: AtomicBool::new(false),
            wanted_by: Mutex::new(vec![me]),
        });
        running.insert(hex.into(), part.clone());
        Ok(Some(part))
    }

    async fn chunk(self: &Arc<Self>, part: &Arc<Partial>, index: u64) -> Result<(), CacheError> {
        let Some(cell) = part.chunks.get(index as usize) else { return Ok(()) };
        cell.get_or_try_init(|| async {
            let mut last = CacheError::NotFound;
            for attempt in 0..4u32 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(500 << attempt)).await;
                }
                match self.fetch_chunk(part, index).await {
                    Ok(()) => return Ok(()),
                    Err(e @ (CacheError::Io(_) | CacheError::NotFound)) => return Err(e),
                    Err(e) => {
                        tracing::warn!("sha256:{} chunk {index}: {e}", &part.hex[..12]);
                        *part.direct.lock().unwrap() = None;
                        last = e;
                    }
                }
            }
            Err(last)
        })
        .await?;
        self.finish_if_complete(part);
        Ok(())
    }

    async fn fetch_chunk(&self, part: &Arc<Partial>, index: u64) -> Result<(), CacheError> {
        let start = index * CHUNK;
        let end = (start + CHUNK).min(part.size);
        let direct = part.direct.lock().unwrap().clone();
        let request = self
            .http
            .get(direct.unwrap_or_else(|| part.url.clone()))
            .header(header::RANGE, format!("bytes={start}-{}", end - 1))
            .timeout(Duration::from_secs(300));
        let response = request.send().await?;
        let whole = start == 0 && end == part.size;
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {}
            StatusCode::OK if whole => {}
            StatusCode::NOT_FOUND => return Err(CacheError::NotFound),
            StatusCode::OK => return Err(CacheError::Upstream("it does not support partial downloads".into())),
            s => return Err(CacheError::Upstream(format!("HTTP {s}"))),
        }
        if response.url().as_str() != part.url {
            *part.direct.lock().unwrap() = Some(response.url().to_string());
        }
        let mut data = Vec::with_capacity((end - start) as usize);
        let mut body = response.bytes_stream();
        while let Some(piece) = body.next().await {
            data.extend_from_slice(&piece?);
            if data.len() as u64 > end - start {
                return Err(CacheError::Upstream("it sent more than was asked for".into()));
            }
        }
        if data.len() as u64 != end - start {
            return Err(CacheError::Upstream("the connection closed early".into()));
        }
        self.metrics.upstream_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        let part2 = part.clone();
        blocking(move || -> io::Result<()> {
            part2.file.write_all_at(&data, start)?;
            part2.map.write_all_at(&[1], index)
        })
        .await?;
        part.missing.fetch_sub(1, Ordering::AcqRel);
        Ok(())
    }

    fn finish_if_complete(self: &Arc<Self>, part: &Arc<Partial>) {
        if part.missing.load(Ordering::Acquire) != 0 || part.finishing.swap(true, Ordering::AcqRel) {
            return;
        }
        let (cache, part) = (self.clone(), part.clone());
        tokio::spawn(async move {
            let _gate = cache.store.gate.read().await;
            let (store, p) = (cache.store.clone(), part.clone());
            let result = blocking(move || -> io::Result<bool> {
                let mut hasher = Sha256::new();
                crate::store::hash_into(&mut fs::File::open(&p.path)?, &mut hasher)?;
                let good = hex::encode(hasher.finalize()) == p.hex;
                if good {
                    store.adopt(&p.path, &p.hex)?;
                } else {
                    fs::remove_file(&p.path)?;
                }
                let _ = fs::remove_file(&p.map_path);
                Ok(good)
            })
            .await;
            // Links are made under the same lock that adds waiters: nobody falls in between.
            let mut running = cache.running.lock().unwrap();
            match result {
                Ok(true) => {
                    for (project, model) in part.wanted_by.lock().unwrap().iter() {
                        if let Err(e) = cache.store.link(project, model, &part.hex) {
                            tracing::error!("cannot link sha256:{}: {e}", part.hex);
                        }
                    }
                    tracing::info!("cached sha256:{} ({} bytes)", &part.hex[..12], part.size);
                }
                Ok(false) => {
                    tracing::error!("sha256:{} from {} does not match its digest; deleted", part.hex, part.url)
                }
                Err(e) => tracing::error!("cannot store sha256:{}: {e}", part.hex),
            }
            running.remove(&part.hex);
        });
    }

    pub fn downloads(&self) -> usize {
        self.running.lock().unwrap().values().filter(|p| p.missing.load(Ordering::Relaxed) > 0).count()
    }

    /// Lets go of downloads nobody is reading any more; what they fetched stays on disk.
    pub fn release_idle(&self) {
        self.running.lock().unwrap().retain(|_, p| Arc::strong_count(p) > 1 || p.finishing.load(Ordering::Acquire));
    }
}

/// The caches of a project that nobody pulled from for a while.
pub fn expire(store: &Store, project: &str, days: u64) -> io::Result<u64> {
    let limit = auth::now().saturating_sub(days * 86400);
    let mut count = 0;
    for model in store.models(project)? {
        for tag in store.tags(project, &model)? {
            let used = store.tag(project, &model, &tag).map(|r| r.pulled_at.unwrap_or(r.pushed_at));
            if used.is_some_and(|t| t < limit) && store.delete_tag(project, &model, &tag)? {
                count += 1;
            }
        }
    }
    Ok(count)
}

async fn small_body(response: reqwest::Response) -> Result<Vec<u8>, CacheError> {
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(CacheError::NotFound),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(CacheError::Upstream("it refuses anonymous pulls of this model".into()));
        }
        s => return Err(CacheError::Upstream(format!("HTTP {s}"))),
    }
    let mut data = Vec::new();
    let mut body = response.bytes_stream();
    while let Some(piece) = body.next().await {
        data.extend_from_slice(&piece?);
        if data.len() > MAX_MANIFEST {
            return Err(CacheError::Upstream("the manifest is too large".into()));
        }
    }
    Ok(data)
}

/// A digest and size the cache may fetch for this model, when its manifest names it.
pub fn known(store: &Store, project: &str, model: &str, digest: &str) -> Option<u64> {
    store.get_ref(project, model, names::digest_hex(digest)?)
}
