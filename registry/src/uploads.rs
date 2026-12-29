//! Pushes in progress. Ollama sends a file in parts of 100 MB to 1 GB, one after the other, each
//! with a Content-Range, and starts a failed part again from its first byte.

use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::FileExt,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::store::{Store, blocking};

pub struct Upload {
    pub project: String,
    pub model: String,
    path: PathBuf,
    state: tokio::sync::Mutex<State>,
}

struct State {
    size: u64,
    /// Hash of the first `size` bytes, so finishing a 40 GB file does not read it again.
    hasher: Sha256,
    used: Instant,
}

#[derive(Debug)]
pub enum UploadError {
    /// The part does not start where the file ends.
    Range(u64),
    /// The connection broke; the part is undone.
    Client(String),
    Digest,
    Io(io::Error),
}

impl From<io::Error> for UploadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Default)]
pub struct Uploads(Mutex<HashMap<String, Arc<Upload>>>);

/// Bytes hashed and written per step.
const STEP: usize = 1024 * 1024;

impl Uploads {
    pub fn start(&self, store: &Store, project: &str, model: &str) -> io::Result<String> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let id = hex::encode(random);
        let path = store.upload_path(&id);
        fs::File::create(&path)?;
        let state = State { size: 0, hasher: Sha256::new(), used: Instant::now() };
        let upload = Upload { project: project.into(), model: model.into(), path, state: state.into() };
        self.0.lock().unwrap().insert(id.clone(), Arc::new(upload));
        Ok(id)
    }

    pub fn get(&self, id: &str, project: &str, model: &str) -> Option<Arc<Upload>> {
        self.0.lock().unwrap().get(id).filter(|u| u.project == project && u.model == model).cloned()
    }

    pub fn drop_upload(&self, id: &str) {
        if let Some(u) = self.0.lock().unwrap().remove(id) {
            let _ = fs::remove_file(&u.path);
        }
    }

    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// Removes pushes that stopped long ago. One that is receiving data holds its lock.
    pub fn expire(&self, age: Duration) {
        self.0.lock().unwrap().retain(|_, u| {
            let stale = u.state.try_lock().is_ok_and(|s| s.used.elapsed() > age);
            if stale {
                let _ = fs::remove_file(&u.path);
            }
            !stale
        });
    }
}

impl Upload {
    pub async fn size(&self) -> u64 {
        self.state.lock().await.size
    }

    /// Adds a part and returns the new size. `start` is where the client says the part begins.
    pub async fn append<S, E>(&self, start: Option<u64>, mut body: S) -> Result<u64, UploadError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let mut state = self.state.lock().await;
        state.used = Instant::now();
        // The state only changes when the whole part is in, so a part that breaks off, or a
        // request that is dropped halfway, leaves everything as it was.
        let (mut offset, mut hasher) = match start {
            None => (state.size, state.hasher.clone()),
            Some(s) if s == state.size => (s, state.hasher.clone()),
            // The answer to this part got lost and the client sends it again.
            Some(s) if s < state.size => (s, self.hash_prefix(s).await?),
            Some(_) => return Err(UploadError::Range(state.size)),
        };
        let path = self.path.clone();
        let file = Arc::new(blocking(move || fs::OpenOptions::new().write(true).open(path)).await?);
        let mut buffer = BytesMut::with_capacity(STEP * 2);
        loop {
            let next = body.next().await;
            let end = next.is_none();
            if let Some(chunk) = next {
                buffer.extend_from_slice(&chunk.map_err(|e| UploadError::Client(e.to_string()))?);
            }
            if buffer.len() >= STEP || (end && !buffer.is_empty()) {
                let data = buffer.split().freeze();
                let length = data.len() as u64;
                let file = file.clone();
                hasher = blocking(move || -> io::Result<Sha256> {
                    file.write_all_at(&data, offset)?;
                    hasher.update(&data);
                    Ok(hasher)
                })
                .await?;
                offset += length;
            }
            if end {
                break;
            }
        }
        *state = State { size: offset, hasher, used: Instant::now() };
        Ok(offset)
    }

    async fn hash_prefix(&self, length: u64) -> io::Result<Sha256> {
        let path = self.path.clone();
        blocking(move || {
            let mut hasher = Sha256::new();
            crate::store::hash_into(&mut io::Read::take(fs::File::open(path)?, length), &mut hasher)?;
            Ok(hasher)
        })
        .await
    }

    /// Checks the content and moves it into the store, linked to the model.
    pub async fn finish(&self, store: &Arc<Store>, hex: &str) -> Result<u64, UploadError> {
        let state = self.state.lock().await;
        if hex::encode(state.hasher.clone().finalize()) != hex {
            return Err(UploadError::Digest);
        }
        let _gate = store.gate.read().await;
        let (store, path, hex, size) = (store.clone(), self.path.clone(), hex.to_string(), state.size);
        let (project, model) = (self.project.clone(), self.model.clone());
        blocking(move || -> io::Result<()> {
            // A part that was sent again may have been shorter than the first try.
            fs::OpenOptions::new().write(true).open(&path)?.set_len(size)?;
            store.adopt(&path, &hex)?;
            store.link(&project, &model, &hex)
        })
        .await?;
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::sha256_hex;
    use futures_util::stream;

    fn body(parts: &[&'static [u8]]) -> impl Stream<Item = Result<Bytes, String>> + Unpin {
        stream::iter(parts.iter().map(|p| Ok(Bytes::from_static(p))).collect::<Vec<_>>())
    }

    #[tokio::test]
    async fn parts_retries_and_broken_connections() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let uploads = Uploads::default();
        let id = uploads.start(&store, "team", "m").unwrap();
        let up = uploads.get(&id, "team", "m").unwrap();
        assert!(uploads.get(&id, "other", "m").is_none());

        assert_eq!(up.append(Some(0), body(&[b"hello ", b"big "])).await.unwrap(), 10);
        assert!(matches!(up.append(Some(11), body(&[b"x"])).await, Err(UploadError::Range(10))));

        // The connection breaks halfway: undone, and the same part can be sent again.
        let broken = stream::iter(vec![Ok(Bytes::from_static(b"wor")), Err("reset".to_string())]);
        assert!(matches!(up.append(Some(10), broken).await, Err(UploadError::Client(_))));
        assert_eq!(up.size().await, 10);
        assert_eq!(up.append(Some(10), body(&[b"world"])).await.unwrap(), 15);
        // The answer got lost: the client repeats a part that was already in.
        assert_eq!(up.append(Some(10), body(&[b"world"])).await.unwrap(), 15);

        assert!(matches!(up.finish(&store, &"0".repeat(64)).await, Err(UploadError::Digest)));
        let hex = sha256_hex(b"hello big world");
        assert_eq!(up.finish(&store, &hex).await.unwrap(), 15);
        assert_eq!(store.linked("team", "m", &hex), Some(15));
        assert_eq!(fs::read(store.blob_path(&hex)).unwrap(), b"hello big world");
    }
}
