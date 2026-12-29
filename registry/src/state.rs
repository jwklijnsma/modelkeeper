use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};

use crate::{
    access::Access, auth, cache::Cache, config::Settings, events::Events, jobs::Jobs, metrics::Metrics, store::Store,
    uploads::Uploads,
};

pub struct App {
    pub settings: Settings,
    pub store: Arc<Store>,
    pub cache: Arc<Cache>,
    pub uploads: Uploads,
    pub signer: auth::Signer,
    pub metrics: Arc<Metrics>,
    pub events: Events,
    pub jobs: Jobs,
    pub knocks: Knocks,
    access: RwLock<Arc<Access>>,
}

/// Servers that signed a login correctly with a key nobody registered yet. The panel offers
/// them for approval, so nobody has to copy keys around.
#[derive(Default)]
pub struct Knocks(Mutex<Vec<Knock>>);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Knock {
    pub public_key: String,
    pub fingerprint: String,
    pub ip: Option<String>,
    pub at: u64,
}

impl Knocks {
    pub fn add(&self, public_key: &str, ip: Option<String>) {
        let mut list = self.0.lock().unwrap();
        list.retain(|k| k.public_key != public_key);
        list.insert(
            0,
            Knock { public_key: public_key.into(), fingerprint: auth::fingerprint(public_key), ip, at: auth::now() },
        );
        list.truncate(20);
    }

    pub fn list(&self, access: &Access) -> Vec<Knock> {
        let known = |k: &Knock| access.clients.iter().any(|c| c.public_key.as_deref() == Some(&k.public_key));
        self.0.lock().unwrap().iter().filter(|k| !known(k)).cloned().collect()
    }
}

impl App {
    pub fn new(settings: Settings) -> Result<Arc<Self>, String> {
        let fail = |what: &str, e: std::io::Error| format!("{what}: {e}");
        let data = settings.data.clone();
        let store = Arc::new(Store::open(&data).map_err(|e| fail(&data.display().to_string(), e))?);

        let secret_path = data.join("secret");
        let secret = match std::fs::read(&secret_path) {
            Ok(s) if s.len() >= 32 => s,
            _ => {
                let mut s = vec![0u8; 32];
                getrandom::fill(&mut s).map_err(|e| e.to_string())?;
                crate::store::write_atomic(&secret_path, &s).map_err(|e| fail("secret", e))?;
                s
            }
        };

        let access_path = data.join("access.json");
        let access = match std::fs::read(&access_path) {
            Ok(d) => serde_json::from_slice(&d).map_err(|e| format!("access.json: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Access::default(),
            Err(e) => return Err(fail("access.json", e)),
        };

        let http = reqwest::Client::builder()
            .user_agent(concat!("modelkeeper/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let metrics = Arc::new(Metrics::default());
        Ok(Arc::new(Self {
            cache: Arc::new(Cache::new(http.clone(), store.clone(), metrics.clone())),
            uploads: Uploads::default(),
            signer: auth::Signer::new(secret),
            events: Events::open(&data),
            jobs: Jobs::new(http),
            knocks: Knocks::default(),
            access: RwLock::new(Arc::new(access)),
            store,
            metrics,
            settings,
        }))
    }

    pub fn access(&self) -> Arc<Access> {
        self.access.read().unwrap().clone()
    }

    pub fn set_access(&self, access: Access) -> std::io::Result<()> {
        let data = serde_json::to_vec_pretty(&access)?;
        let mut current = self.access.write().unwrap();
        crate::store::write_atomic(&self.settings.data.join("access.json"), &data)?;
        *current = Arc::new(access);
        Ok(())
    }
}
