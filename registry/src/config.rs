//! Settings, all from the environment.

use std::{net::SocketAddr, path::PathBuf, time::Duration};

pub struct Settings {
    /// The registry itself: what Ollama talks to.
    pub listen: SocketAddr,
    /// The admin API (panel) and metrics. Keep it off the public network.
    pub admin_listen: SocketAddr,
    pub data: PathBuf,
    /// Shared secret between the panel and the admin API.
    pub admin_token: String,
    /// URL clients use, e.g. https://models.example.net. Decides the scheme behind a TLS proxy.
    pub public_url: Option<String>,
    /// How long an unreferenced file is kept: covers pushes that are still running.
    pub gc_grace: Duration,
    pub gc_interval: Duration,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn parsed<T: std::str::FromStr>(name: &str, default: T) -> Result<T, String> {
    match var(name) {
        None => Ok(default),
        Some(v) => v.parse().map_err(|_| format!("{name}: cannot read {v:?}")),
    }
}

impl Settings {
    pub fn from_env() -> Result<Self, String> {
        let admin_token = match (var("MK_REGISTRY_TOKEN"), var("MK_REGISTRY_TOKEN_FILE")) {
            (Some(t), _) => t,
            (None, Some(f)) => {
                std::fs::read_to_string(&f).map_err(|e| format!("MK_REGISTRY_TOKEN_FILE {f}: {e}"))?.trim().to_string()
            }
            (None, None) => return Err("set MK_REGISTRY_TOKEN (openssl rand -hex 32)".into()),
        };
        if admin_token.len() < 24 {
            return Err("MK_REGISTRY_TOKEN is too short: use at least 24 characters".into());
        }
        let public_url = var("MK_PUBLIC_URL").map(|u| u.trim_end_matches('/').to_string());
        if let Some(u) = &public_url
            && !(u.starts_with("http://") || u.starts_with("https://"))
        {
            return Err("MK_PUBLIC_URL must start with http:// or https://".into());
        }
        Ok(Self {
            listen: parsed("MK_LISTEN", "0.0.0.0:5000".parse().unwrap())?,
            admin_listen: parsed("MK_ADMIN_LISTEN", "0.0.0.0:5001".parse().unwrap())?,
            data: var("MK_DATA").unwrap_or_else(|| "/data".into()).into(),
            admin_token,
            public_url,
            gc_grace: Duration::from_secs(parsed("MK_GC_GRACE_HOURS", 24u64)? * 3600),
            gc_interval: Duration::from_secs(parsed("MK_GC_INTERVAL_HOURS", 6u64)?.max(1) * 3600),
        })
    }
}
