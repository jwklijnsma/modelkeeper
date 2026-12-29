//! The activity log: who pulled and pushed what. Kept in memory, written to events.jsonl.

use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

const KEEP: usize = 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub at: u64,
    pub action: String,
    pub project: String,
    pub model: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub client: Option<String>,
    #[serde(default)]
    pub ip: Option<String>,
}

pub struct Events {
    path: PathBuf,
    recent: Mutex<VecDeque<Event>>,
}

impl Events {
    pub fn open(root: &Path) -> Self {
        let path = root.join("events.jsonl");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let mut recent: VecDeque<Event> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        while recent.len() > KEEP {
            recent.pop_front();
        }
        Self { path, recent: Mutex::new(recent) }
    }

    pub fn add(&self, event: Event) {
        let mut recent = self.recent.lock().unwrap();
        recent.push_back(event);
        if recent.len() > KEEP {
            recent.pop_front();
        }
        if let Err(e) = self.write(&recent) {
            tracing::warn!("cannot write {}: {e}", self.path.display());
        }
    }

    /// Appends the newest event; starts the file again from memory once it is large.
    fn write(&self, recent: &VecDeque<Event>) -> io::Result<()> {
        let Some(last) = recent.back() else { return Ok(()) };
        let large = fs::metadata(&self.path).is_ok_and(|m| m.len() > 2 * 1024 * 1024);
        if large {
            let mut data = Vec::new();
            for e in recent {
                serde_json::to_writer(&mut data, e)?;
                data.push(b'\n');
            }
            return crate::store::write_atomic(&self.path, &data);
        }
        let mut line = serde_json::to_vec(last)?;
        line.push(b'\n');
        fs::OpenOptions::new().create(true).append(true).open(&self.path)?.write_all(&line)
    }

    /// Newest first.
    pub fn latest(&self, limit: usize) -> Vec<Event> {
        self.recent.lock().unwrap().iter().rev().take(limit).cloned().collect()
    }
}
