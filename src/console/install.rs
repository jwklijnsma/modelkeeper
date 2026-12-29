use laravel::console::{Console, command};
use laravel::model::create;

use crate::models::{Project, ProjectKind, User};

/// First start: add the project "library", a cache of ollama.com.
#[command("modelkeeper:install")]
async fn install(console: &mut Console) -> laravel::Result<()> {
    // Only in an empty installation: a project that somebody deleted does not come back...
    if User::query().exists().await? || Project::query().exists().await? {
        return Ok(());
    }
    create!(Project {
        name: "library",
        description: "Cache of the models on ollama.com",
        kind: ProjectKind::Cache,
        public: true,
        upstream_url: "https://registry.ollama.ai",
        upstream_namespace: "library",
    })
    .await?;
    console.success("Added the project library, a cache of ollama.com.");
    Ok(())
}
