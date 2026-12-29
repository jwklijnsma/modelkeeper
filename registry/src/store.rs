//! Files on disk. Everything is content-addressed; a model "has" a blob through an empty link
//! file, and nothing outside a model's links can be read through that model.
//!
//!   blobs/sha256/ab/<hex>              the content (model layers and manifests)
//!   partial/<hex>, <hex>.map           cache downloads in progress (cache.rs)
//!   uploads/<id>                       pushes in progress (uploads.rs)
//!   repos/<project>/<model>/
//!     blobs/<hex>                      link: this model may serve the blob
//!     refs/<hex>                       cache: a blob the upstream has, with its size
//!     tags/<tag>.json                  TagRecord
//!
//! These functions block; call them through `blocking`.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use crate::{auth, names};

/// Manifests of models that keep every tensor in its own blob are large.
pub const MAX_MANIFEST: usize = 16 * 1024 * 1024;

pub struct Store {
    root: PathBuf,
    /// Held for reading by whoever adds links and tags, for writing by the cleanup.
    pub gate: tokio::sync::RwLock<()>,
    tag_lock: Mutex<()>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TagRecord {
    pub digest: String,
    pub pushed_at: u64,
    #[serde(default)]
    pub pushed_by: Option<String>,
    #[serde(default)]
    pub pulled_at: Option<u64>,
    #[serde(default)]
    pub pulls: u64,
    /// Cache: when the upstream was last asked.
    #[serde(default)]
    pub checked_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Descriptor {
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, rename = "mediaType")]
    pub media_type: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Manifest {
    #[serde(default, rename = "mediaType")]
    pub media_type: String,
    #[serde(default)]
    pub config: Option<Descriptor>,
    #[serde(default)]
    pub layers: Vec<Descriptor>,
    /// A list with one manifest per runner (Ollama) or platform (OCI).
    #[serde(default)]
    pub manifests: Vec<Descriptor>,
}

impl Manifest {
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        let m: Self = serde_json::from_slice(data).map_err(|e| format!("not a manifest: {e}"))?;
        for d in m.files().chain(&m.manifests) {
            if names::digest_hex(&d.digest).is_none() {
                return Err(format!("invalid digest {:?}", d.digest));
            }
        }
        Ok(m)
    }

    /// Config and layers. Ollama leaves the config of some manifests empty.
    pub fn files(&self) -> impl Iterator<Item = &Descriptor> {
        self.config.iter().filter(|c| !c.digest.is_empty()).chain(&self.layers)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cleanup {
    pub links: u64,
    pub blobs: u64,
    pub bytes: u64,
}

pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

fn list(dir: &Path) -> io::Result<Vec<String>> {
    match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
        Ok(entries) => {
            let mut out = entries
                .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect::<io::Result<Vec<_>>>()?;
            out.sort();
            Ok(out)
        }
    }
}

fn remove(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Feeds everything `from` has to the hasher.
pub fn hash_into(from: &mut impl io::Read, hasher: &mut sha2::Sha256) -> io::Result<()> {
    use sha2::Digest;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Written next to the target and renamed, so a reader never sees half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("a file has a directory");
    fs::create_dir_all(dir)?;
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let tmp = dir.join(format!(".tmp-{}", hex::encode(random)));
    let write = || -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        io::Write::write_all(&mut f, data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

fn older(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d >= age))
}

impl Store {
    pub fn open(root: &Path) -> io::Result<Self> {
        for dir in ["blobs/sha256", "partial", "uploads", "repos"] {
            fs::create_dir_all(root.join(dir))?;
        }
        // Pushes do not survive a restart: the client starts that file again.
        for name in list(&root.join("uploads"))? {
            remove(&root.join("uploads").join(name))?;
        }
        Ok(Self { root: root.into(), gate: Default::default(), tag_lock: Mutex::new(()) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn upload_path(&self, id: &str) -> PathBuf {
        self.root.join("uploads").join(id)
    }

    pub fn partial_path(&self, hex: &str) -> PathBuf {
        self.root.join("partial").join(hex)
    }

    pub fn blob_path(&self, hex: &str) -> PathBuf {
        self.root.join("blobs/sha256").join(&hex[..2]).join(hex)
    }

    fn repo(&self, project: &str, model: &str) -> PathBuf {
        self.root.join("repos").join(project).join(model)
    }

    fn link_path(&self, project: &str, model: &str, hex: &str) -> PathBuf {
        self.repo(project, model).join("blobs").join(hex)
    }

    fn tag_path(&self, project: &str, model: &str, tag: &str) -> PathBuf {
        self.repo(project, model).join("tags").join(format!("{tag}.json"))
    }

    // ---- blobs ----

    pub fn blob_size(&self, hex: &str) -> Option<u64> {
        fs::metadata(self.blob_path(hex)).ok().map(|m| m.len())
    }

    /// Size of a blob this model may serve.
    pub fn linked(&self, project: &str, model: &str, hex: &str) -> Option<u64> {
        self.link_path(project, model, hex).exists().then(|| self.blob_size(hex)).flatten()
    }

    pub fn link(&self, project: &str, model: &str, hex: &str) -> io::Result<()> {
        let path = self.link_path(project, model, hex);
        fs::create_dir_all(path.parent().unwrap())?;
        // A fresh time also protects a file that a running push skipped because it was here.
        fs::File::create(path)?.set_modified(SystemTime::now())
    }

    /// Moves a finished, verified file into place.
    pub fn adopt(&self, from: &Path, hex: &str) -> io::Result<()> {
        let to = self.blob_path(hex);
        fs::create_dir_all(to.parent().unwrap())?;
        if to.exists() {
            fs::File::open(&to)?.set_modified(SystemTime::now())?;
            return fs::remove_file(from);
        }
        fs::File::open(from)?.sync_all()?;
        fs::rename(from, to)
    }

    pub fn put_small(&self, project: &str, model: &str, data: &[u8]) -> io::Result<String> {
        let hex = auth::sha256_hex(data);
        if self.blob_size(&hex).is_none() {
            write_atomic(&self.blob_path(&hex), data)?;
        }
        self.link(project, model, &hex)?;
        Ok(hex)
    }

    /// A small blob of this model: manifests, configs, templates.
    pub fn read_small(&self, project: &str, model: &str, hex: &str, max: usize) -> Option<Vec<u8>> {
        let size = self.linked(project, model, hex)?;
        (size <= max as u64).then(|| fs::read(self.blob_path(hex)).ok()).flatten()
    }

    pub fn manifest(&self, project: &str, model: &str, hex: &str) -> Option<Manifest> {
        Manifest::parse(&self.read_small(project, model, hex, MAX_MANIFEST)?).ok()
    }

    // ---- blobs the upstream of a cache has ----

    pub fn set_ref(&self, project: &str, model: &str, d: &Descriptor) -> io::Result<()> {
        let Some(hex) = names::digest_hex(&d.digest) else { return Ok(()) };
        write_atomic(&self.repo(project, model).join("refs").join(hex), d.size.to_string().as_bytes())
    }

    pub fn get_ref(&self, project: &str, model: &str, hex: &str) -> Option<u64> {
        fs::read_to_string(self.repo(project, model).join("refs").join(hex)).ok()?.parse().ok()
    }

    // ---- tags ----

    pub fn tag(&self, project: &str, model: &str, tag: &str) -> Option<TagRecord> {
        serde_json::from_slice(&fs::read(self.tag_path(project, model, tag)).ok()?).ok()
    }

    /// Changes a tag, or creates it. The closure sees the current record.
    pub fn update_tag<E: From<io::Error>>(
        &self,
        project: &str,
        model: &str,
        tag: &str,
        change: impl FnOnce(Option<TagRecord>) -> Result<TagRecord, E>,
    ) -> Result<TagRecord, E> {
        let _guard = self.tag_lock.lock().unwrap_or_else(|e| e.into_inner());
        let record = change(self.tag(project, model, tag))?;
        let data = serde_json::to_vec(&record).map_err(io::Error::from)?;
        write_atomic(&self.tag_path(project, model, tag), &data)?;
        Ok(record)
    }

    pub fn delete_tag(&self, project: &str, model: &str, tag: &str) -> io::Result<bool> {
        let _guard = self.tag_lock.lock().unwrap_or_else(|e| e.into_inner());
        remove(&self.tag_path(project, model, tag))
    }

    /// Forgets the links too; the cleanup removes files nobody else uses.
    pub fn delete_model(&self, project: &str, model: &str) -> io::Result<bool> {
        let _guard = self.tag_lock.lock().unwrap_or_else(|e| e.into_inner());
        match fs::remove_dir_all(self.repo(project, model)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn projects(&self) -> io::Result<Vec<String>> {
        list(&self.root.join("repos"))
    }

    pub fn models(&self, project: &str) -> io::Result<Vec<String>> {
        list(&self.root.join("repos").join(project))
    }

    pub fn tags(&self, project: &str, model: &str) -> io::Result<Vec<String>> {
        Ok(list(&self.repo(project, model).join("tags"))?
            .into_iter()
            .filter_map(|f| f.strip_suffix(".json").map(str::to_string))
            .filter(|t| names::valid_tag(t))
            .collect())
    }

    // ---- sizes and cleanup ----

    /// Everything a manifest needs, itself included: hex -> size.
    pub fn closure(&self, project: &str, model: &str, hex: &str) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        let mut todo = vec![(hex.to_string(), 0)];
        while let Some((hex, depth)) = todo.pop() {
            if out.insert(hex.clone(), self.blob_size(&hex).unwrap_or(0)).is_some() {
                continue;
            }
            let Some(m) = self.manifest(project, model, &hex) else { continue };
            for d in m.files() {
                if let Some(h) = names::digest_hex(&d.digest) {
                    out.insert(h.into(), self.blob_size(h).unwrap_or(d.size));
                }
            }
            if depth < 3 {
                todo.extend(m.manifests.iter().filter_map(|d| Some((names::digest_hex(&d.digest)?.into(), depth + 1))));
            }
        }
        out
    }

    /// Bytes on disk for a project, a blob shared by two models counted once.
    pub fn project_bytes(&self, project: &str) -> io::Result<u64> {
        let mut seen = BTreeSet::new();
        for model in self.models(project)? {
            seen.extend(list(&self.repo(project, &model).join("blobs"))?);
        }
        Ok(seen.iter().filter_map(|h| self.blob_size(h)).sum())
    }

    pub fn total_bytes(&self) -> io::Result<(u64, u64)> {
        let (mut count, mut bytes) = (0, 0);
        let root = self.root.join("blobs/sha256");
        for shard in list(&root)? {
            for name in list(&root.join(&shard))? {
                if names::is_hex256(&name) {
                    count += 1;
                    bytes += self.blob_size(&name).unwrap_or(0);
                }
            }
        }
        Ok((count, bytes))
    }

    /// Removes links no tag needs, then files nothing links to. Both only once they are older
    /// than `grace`, because a push uploads its files before it names them in a manifest.
    /// The caller holds the gate for writing.
    pub fn cleanup(&self, grace: Duration) -> io::Result<Cleanup> {
        let mut done = Cleanup::default();
        let mut used = HashSet::new();
        for project in self.projects()? {
            for model in self.models(&project)? {
                let repo = self.repo(&project, &model);
                let mut live = HashSet::new();
                for tag in self.tags(&project, &model)? {
                    // An unreadable tag must not cost anyone a model.
                    let record = self.tag(&project, &model, &tag).ok_or_else(|| {
                        io::Error::other(format!("cannot read tag {project}/{model}:{tag}; cleanup stopped"))
                    })?;
                    if let Some(hex) = names::digest_hex(&record.digest) {
                        live.extend(self.closure(&project, &model, hex).into_keys());
                    }
                }
                for kind in ["blobs", "refs"] {
                    for hex in list(&repo.join(kind))? {
                        let path = repo.join(kind).join(&hex);
                        if !live.contains(&hex) && older(&path, grace) {
                            done.links += u64::from(remove(&path)? && kind == "blobs");
                        } else if kind == "blobs" {
                            used.insert(hex);
                        }
                    }
                }
                // Empty models disappear (remove_dir refuses a directory that is not empty).
                for sub in ["blobs", "refs", "tags"] {
                    let _ = fs::remove_dir(repo.join(sub));
                }
                let _ = fs::remove_dir(&repo);
            }
            let _ = fs::remove_dir(self.root.join("repos").join(&project));
        }
        let root = self.root.join("blobs/sha256");
        for shard in list(&root)? {
            for name in list(&root.join(&shard))? {
                let path = root.join(&shard).join(&name);
                if !used.contains(&name) && older(&path, grace) {
                    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    if remove(&path)? {
                        done.blobs += 1;
                        done.bytes += size;
                    }
                }
            }
        }
        // Cache downloads nobody finished.
        for name in list(&self.root.join("partial"))? {
            let path = self.root.join("partial").join(&name);
            if older(&path, grace.max(Duration::from_secs(24 * 3600))) {
                remove(&path)?;
            }
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(hex: &str) -> String {
        format!("sha256:{hex}")
    }

    fn push(s: &Store, project: &str, model: &str, tag: &str, layers: &[&[u8]]) -> String {
        let layers: Vec<_> = layers
            .iter()
            .map(|l| {
                let hex = s.put_small(project, model, l).unwrap();
                serde_json::json!({"digest": digest(&hex), "size": l.len()})
            })
            .collect();
        let m = serde_json::to_vec(&serde_json::json!({"config": {"digest": ""}, "layers": layers})).unwrap();
        let hex = s.put_small(project, model, &m).unwrap();
        s.update_tag(project, model, tag, |_| {
            Ok::<_, io::Error>(TagRecord { digest: digest(&hex), ..Default::default() })
        })
        .unwrap();
        hex
    }

    #[test]
    fn cleanup_removes_only_what_nothing_uses() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        push(&s, "team", "a", "v1", &[b"shared", b"only v1"]);
        push(&s, "team", "a", "v2", &[b"shared", b"only v2"]);
        push(&s, "other", "b", "v1", &[b"shared"]);

        let nothing = s.cleanup(Duration::ZERO).unwrap();
        assert_eq!((nothing.links, nothing.blobs), (0, 0));

        s.delete_tag("team", "a", "v1").unwrap();
        // Within the grace period nothing happens.
        assert_eq!(s.cleanup(Duration::from_secs(60)).unwrap().blobs, 0);
        let done = s.cleanup(Duration::ZERO).unwrap();
        assert_eq!((done.links, done.blobs), (2, 2)); // the v1 manifest and "only v1"
        assert!(s.linked("team", "a", &auth::sha256_hex(b"shared")).is_some());

        s.delete_model("team", "a").unwrap();
        s.cleanup(Duration::ZERO).unwrap();
        assert!(s.linked("other", "b", &auth::sha256_hex(b"shared")).is_some());
        assert_eq!(s.projects().unwrap(), ["other"]);
    }

    #[test]
    fn a_manifest_list_keeps_the_layers_of_its_children() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        let layer = s.put_small("team", "m", b"tensor").unwrap();
        let child = serde_json::json!({"layers": [{"digest": digest(&layer), "size": 6}]}).to_string();
        let child = s.put_small("team", "m", child.as_bytes()).unwrap();
        let parent = serde_json::json!({"manifests": [{"digest": digest(&child)}]}).to_string();
        let parent = s.put_small("team", "m", parent.as_bytes()).unwrap();
        s.update_tag("team", "m", "latest", |_| {
            Ok::<_, io::Error>(TagRecord { digest: digest(&parent), ..Default::default() })
        })
        .unwrap();
        assert_eq!(s.cleanup(Duration::ZERO).unwrap().blobs, 0);
        assert_eq!(s.closure("team", "m", &parent).len(), 3);
    }

    #[test]
    fn a_broken_tag_stops_the_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        push(&s, "team", "a", "v1", &[b"x"]);
        fs::write(s.tag_path("team", "a", "v1"), b"{").unwrap();
        assert!(s.cleanup(Duration::ZERO).is_err());
        assert!(s.linked("team", "a", &auth::sha256_hex(b"x")).is_some());
    }

    #[test]
    fn blobs_are_only_readable_through_a_model_that_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        let hex = s.put_small("secret", "m", b"weights").unwrap();
        assert!(s.linked("secret", "m", &hex).is_some());
        assert!(s.linked("team", "m", &hex).is_none());
        assert!(s.read_small("team", "m", &hex, 100).is_none());
    }
}
