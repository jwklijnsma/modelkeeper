//! modelkeeper-registry: a registry and pull-through cache for Ollama models.

use modelkeeper_registry::{VERSION, admin, config, registry, state};

use std::{io::IsTerminal, io::Read, io::Write, net::SocketAddr, process::ExitCode, time::Duration};

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        // For the container's health check: the image has no shell or curl.
        Some("healthcheck") => return if healthy() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        Some("--version") => {
            println!("{}", VERSION);
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("unknown command {other}; settings come from the environment, see the documentation");
            return ExitCode::FAILURE;
        }
        None => {}
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("MK_LOG").unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt()
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(filter)
        .with_target(false)
        .init();
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn healthy() -> bool {
    let port = std::env::var("MK_LISTEN").ok().and_then(|l| l.parse::<SocketAddr>().ok()).map_or(5000, |a| a.port());
    let check = || -> std::io::Result<bool> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut s = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /healthz HTTP/1.0\r\n\r\n")?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        Ok(answer.contains(" 200 "))
    };
    check().unwrap_or(false)
}

#[tokio::main]
async fn serve() -> Result<(), String> {
    let settings = config::Settings::from_env()?;
    let (listen, admin_listen, interval) = (settings.listen, settings.admin_listen, settings.gc_interval);
    let app = state::App::new(settings)?;

    let bind = |a: SocketAddr| async move { tokio::net::TcpListener::bind(a).await.map_err(|e| format!("{a}: {e}")) };
    let (public, private) = (bind(listen).await?, bind(admin_listen).await?);
    tracing::info!("registry on {listen}, admin API and metrics on {admin_listen}");

    let worker = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(interval).await;
            if let Err(e) = admin::cleanup(&worker, worker.settings.gc_grace).await {
                tracing::error!("cleanup: {e}");
            }
        }
    });

    let service = registry::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::select! {
        r = axum::serve(public, service) => r.map_err(|e| e.to_string()),
        r = axum::serve(private, admin::router(app)) => r.map_err(|e| e.to_string()),
        () = stop() => { tracing::info!("stopping"); Ok(()) }
    }
}

/// Transfers in progress are cut off: clients continue them with the next try.
async fn stop() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
