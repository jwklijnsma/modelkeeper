//! Projects and clients: who may pull from and push to what. The panel owns this and sends the
//! whole set at once; the registry keeps a copy on disk, so it keeps working without the panel.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::names;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    Pull,
    Push,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Upstream {
    /// Base URL of the registry to copy from, e.g. https://registry.ollama.ai
    pub url: String,
    /// Namespace there, e.g. library
    pub namespace: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    /// Anyone who can reach the registry may pull.
    #[serde(default)]
    pub public: bool,
    /// A tag cannot be pointed at another model once it is pushed.
    #[serde(default)]
    pub immutable_tags: bool,
    #[serde(default)]
    pub quota_bytes: Option<u64>,
    /// Set: this project is a cache of another registry and cannot be pushed to.
    #[serde(default)]
    pub upstream: Option<Upstream>,
    /// Cache: ask the upstream for a newer version of a tag after this long.
    #[serde(default = "default_refresh")]
    pub refresh_secs: u64,
    /// Cache: forget models nobody pulled for this many days.
    #[serde(default)]
    pub expire_days: Option<u64>,
}

fn default_refresh() -> u64 {
    3600
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    /// Shown in the activity log, and the user name for a password login.
    pub name: String,
    /// Ollama's key: the base64 part of ~/.ollama/id_ed25519.pub
    #[serde(default)]
    pub public_key: Option<String>,
    /// SHA-256 (hex) of the random token, for oras, skopeo and scripts.
    #[serde(default)]
    pub token_sha256: Option<String>,
    /// Project name to right; push includes pull.
    #[serde(default)]
    pub grants: BTreeMap<String, Right>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Access {
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub clients: Vec<Client>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// Not logged in: answer with a challenge.
    LoginNeeded,
    Denied(String),
}

impl Access {
    pub fn check(&self) -> Result<(), String> {
        for p in &self.projects {
            if !names::valid_project(&p.name) {
                return Err(format!("invalid project name {:?}", p.name));
            }
            if let Some(u) = &p.upstream {
                if !(u.url.starts_with("https://") || u.url.starts_with("http://")) {
                    return Err(format!("project {}: the upstream must be a http(s) URL", p.name));
                }
                if !names::valid_project(&u.namespace) {
                    return Err(format!("project {}: invalid upstream namespace", p.name));
                }
            }
        }
        for c in &self.clients {
            if let Some(h) = &c.token_sha256
                && !names::is_hex256(h)
            {
                return Err(format!("client {}: token_sha256 is not a SHA-256", c.name));
            }
            if c.id.is_empty() || c.id.contains('.') {
                return Err(format!("client {}: invalid id", c.name));
            }
        }
        Ok(())
    }

    pub fn project(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }

    pub fn client(&self, id: &str) -> Option<&Client> {
        self.clients.iter().find(|c| c.id == id)
    }

    pub fn decide(&self, client: Option<&Client>, project: &str, want: Right) -> Decision {
        let found = self.project(project);
        if want == Right::Pull && found.is_some_and(|p| p.public) {
            return Decision::Allowed;
        }
        let Some(client) = client else {
            return Decision::LoginNeeded;
        };
        // The same answer for "no such project" and "not yours": names do not leak.
        let (Some(p), Some(right)) = (found, client.grants.get(project)) else {
            return Decision::Denied(format!("{} has no access to project {project}", client.name));
        };
        if *right < want {
            return Decision::Denied(format!("{} may pull from project {project}, not push to it", client.name));
        }
        if want == Right::Push && p.upstream.is_some() {
            return Decision::Denied(format!("project {project} is a cache: push to another project"));
        }
        Decision::Allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Access {
        serde_json::from_value(serde_json::json!({
            "projects": [
                {"name": "library", "public": true, "upstream": {"url": "https://registry.ollama.ai", "namespace": "library"}},
                {"name": "team"},
            ],
            "clients": [
                {"id": "1", "name": "gpu-1", "grants": {"team": "pull"}},
                {"id": "2", "name": "ci", "grants": {"team": "push", "library": "push"}},
                {"id": "3", "name": "nobody"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn rights() {
        let a = access();
        let c = |id| a.client(id);
        assert_eq!(a.decide(None, "library", Right::Pull), Decision::Allowed);
        assert_eq!(a.decide(None, "library", Right::Push), Decision::LoginNeeded);
        assert_eq!(a.decide(None, "team", Right::Pull), Decision::LoginNeeded);
        assert_eq!(a.decide(None, "missing", Right::Pull), Decision::LoginNeeded);
        assert_eq!(a.decide(c("1"), "team", Right::Pull), Decision::Allowed);
        assert!(matches!(a.decide(c("1"), "team", Right::Push), Decision::Denied(_)));
        assert_eq!(a.decide(c("2"), "team", Right::Push), Decision::Allowed);
        assert_eq!(a.decide(c("2"), "team", Right::Pull), Decision::Allowed);
        assert!(matches!(a.decide(c("2"), "library", Right::Push), Decision::Denied(_)));
        assert!(matches!(a.decide(c("3"), "team", Right::Pull), Decision::Denied(_)));
        assert!(matches!(a.decide(c("3"), "missing", Right::Pull), Decision::Denied(_)));
    }

    #[test]
    fn bad_sets_are_refused() {
        let mut a = access();
        a.projects[1].name = "../x".into();
        assert!(a.check().is_err());
        let mut a = access();
        a.projects[0].upstream.as_mut().unwrap().url = "file:///etc".into();
        assert!(a.check().is_err());
    }
}
