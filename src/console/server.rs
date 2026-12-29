use laravel::console::{Console, command};
use laravel::model::{create, update};

use crate::http::handlers::servers::check_url;
use crate::models::{AuditLog, Client, ClientKind, Grant, Project, ProjectKind, Server};
use crate::services::{ollama, registry};

/// Add an Ollama server, or bring an existing one up to date. For Ansible and scripts.
///
/// Prints "Nothing to do" when all was there already. Access is only added, never taken away.
#[command("modelkeeper:server")]
async fn server(
    name: String,
    /// Its API, e.g. http://192.168.1.21:11434
    url: String,
    /// The content of id_ed25519.pub on that server; needed for --push and --pull
    #[arg(long)]
    key: Option<String>,
    /// Project it may pull from and push to; made when it does not exist. Can be repeated
    #[arg(long)]
    push: Vec<String>,
    /// Project it may pull from. Can be repeated
    #[arg(long)]
    pull: Vec<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let key = match key.as_deref().map(Client::parse_key) {
        Some(None) => {
            console.error("--key is not the content of an id_ed25519.pub file.");
            return Ok(1);
        }
        Some(key) => key,
        None if !push.is_empty() || !pull.is_empty() => {
            console.error("--push and --pull need --key: the registry knows a server by its key.");
            return Ok(1);
        }
        None => None,
    };
    if let Some(bad) = push.iter().find(|p| !Project::valid_name(p)) {
        console.error(format!("{bad}: use lower case letters, digits, dashes and underscores for a project."));
        return Ok(1);
    }

    let mut changes = vec![];
    let url = check_url(&url)?;
    let mut server = match Server::first_where(Server::name.eq(&name)).await? {
        Some(mut server) => {
            if server.url != url {
                update!(server { url }).await?;
                AuditLog::write("server.updated", &server.name, &server.url).await?;
                changes.push(format!("{name} is now at {}", server.url));
            }
            server
        }
        None => {
            let server = create!(Server { name: &name, url }).await?;
            AuditLog::write("server.created", &server.name, &server.url).await?;
            changes.push(format!("added the server {name}"));
            server
        }
    };

    if let Some(key) = key {
        let client = match Client::first_where(Client::public_key.eq(&key)).await? {
            Some(client) => client,
            None => match Client::first_where(Client::name.eq(&name)).await? {
                Some(client) if client.kind != ClientKind::Ollama => {
                    console.error(format!("{name} is the name of a token already."));
                    return Ok(1);
                }
                Some(mut client) => {
                    update!(client { public_key: &key }).await?;
                    AuditLog::write("client.updated", &client.name, "new key").await?;
                    changes.push(format!("{name} has a new key"));
                    client
                }
                None => {
                    let client = create!(Client { name: &name, kind: ClientKind::Ollama, public_key: &key }).await?;
                    AuditLog::write("client.created", &client.name, "").await?;
                    changes.push(format!("added the client {name}"));
                    client
                }
            },
        };
        for (access, names) in [("pull", &pull), ("push", &push)] {
            for project_name in names {
                let project = match Project::first_where(Project::name.eq(project_name)).await? {
                    Some(project) => project,
                    None if access == "push" => {
                        let project = create!(Project { name: project_name, kind: ProjectKind::Hosted }).await?;
                        AuditLog::write("project.created", &project.name, "").await?;
                        changes.push(format!("added the project {project_name}"));
                        project
                    }
                    None => {
                        console.error(format!("There is no project {project_name}."));
                        return Ok(1);
                    }
                };
                if Grant::add(&client, &project, access).await? {
                    AuditLog::write("client.updated", &client.name, &format!("{project_name}: {access}")).await?;
                    changes.push(format!("{} may {access} {project_name}", client.name));
                }
            }
        }
    }

    if changes.is_empty() {
        console.line("Nothing to do.");
        return Ok(0);
    }
    for change in &changes {
        console.line(format!("Changed: {change}."));
    }
    // Both can be away for a moment; the scheduler repeats them...
    if let Err(error) = registry::send_access().await {
        console.warn(format!("The registry gets this later: {error}"));
    }
    ollama::check(&mut server).await?;
    if let Some(error) = &server.last_error {
        console.warn(format!("{name}: {error}"));
    }
    Ok(0)
}
