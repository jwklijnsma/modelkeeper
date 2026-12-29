use std::time::{Duration, Instant};

use laravel::console::{Console, command};

use crate::models::Server;
use crate::services::{ollama, registry, transfers};

/// Send projects and clients to the registry and read the progress of transfers.
#[command("modelkeeper:sync")]
async fn sync(
    /// Seconds to keep trying while the registry starts.
    #[arg(long, default_value_t = 0)]
    wait: u64,
    console: &mut Console,
) -> laravel::Result<()> {
    let start = Instant::now();
    while let Err(error) = sync_once().await {
        if start.elapsed().as_secs() >= wait {
            return Err(error);
        }
        laravel::task::sleep(Duration::from_secs(1)).await;
    }
    console.success("The registry is up to date.");
    Ok(())
}

pub async fn sync_once() -> laravel::Result<()> {
    registry::send_access().await?;
    transfers::refresh().await
}

pub async fn check_servers() -> laravel::Result<()> {
    ollama::check_all(Server::all().await?).await.map(drop)
}
