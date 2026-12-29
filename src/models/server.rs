use laravel::db;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::services::model_ref::ModelRef;

/// A model on an Ollama server, as its /api/tags reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerModel {
    pub name: String,
    pub digest: String,
    pub size: u64,
    pub parameters: Option<String>,
    pub quantization: Option<String>,
}

/// An Ollama server that modelkeeper can ask to pull and push.
#[model]
pub struct Server {
    pub id: u64,
    pub name: String,
    pub url: String,
    pub version: Option<String>,
    /// What it had at the last successful check.
    pub models: Option<db::Json<Vec<ServerModel>>>,
    pub last_error: Option<String>,
    pub checked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Server {
    pub fn installed(&self) -> &[ServerModel] {
        self.models.as_ref().map_or(&[], |m| m.0.as_slice())
    }

    pub fn has(&self, name: &str) -> bool {
        self.installed().iter().any(|m| m.name == name)
    }

    /// `same` or `other` (an older or newer version) when the server has this model.
    pub fn version_of(&self, model: &ModelRef, digest: &str) -> Option<&'static str> {
        let name = model.full();
        let found = self.installed().iter().find(|m| m.name == name)?;
        let same = found.digest.trim_start_matches("sha256:") == digest.trim_start_matches("sha256:");
        Some(if same { "same" } else { "other" })
    }
}

#[factory(Server)]
pub struct ServerFactory;

impl ServerFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Server> {
        create!(Server {
            name: format!("server-{}", fake.unique().number(1..=1_000_000)),
            url: "http://ollama.test:11434",
        })
    }
}
