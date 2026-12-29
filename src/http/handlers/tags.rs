use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;
use serde_json::json;

use crate::http::handlers::{catalog, transfers as transfer_pages};
use crate::models::{AuditLog, Project, Server, User};
use crate::services::model_ref::ModelRef;
use crate::services::registry::{self, RegistryError};
use crate::services::transfers;

type Name = Params<(String, String, String)>;

fn model_ref(Params((project, model, tag)): Name) -> laravel::Result<ModelRef> {
    ModelRef::new(&project, &model, &tag).or_abort(404)
}

pub async fn show(name: Name) -> laravel::Result<View> {
    let model = model_ref(name)?;
    let tag = registry::tag(&model).await?;
    let servers: Vec<_> = Server::query()
        .order_by(Server::name)
        .get()
        .await?
        .iter()
        .map(|s| {
            json!({ "id": s.id, "name": s.name, "error": s.last_error, "has": s.version_of(&model, &tag.info.digest) })
        })
        .collect();
    let targets = Project::hosted_names().await?;
    let names = data! {
        project => model.project.clone(), model => model.model.clone(), name => model.tag.clone(),
        short => model.short(), pull => model.command("pull"),
        run => format!("ollama run {}", model.full()),
        tag, servers, targets,
    };
    Ok(view("models.tag", names))
}

#[laravel::input]
#[validate(authenticated)]
pub struct Deploy {
    #[serde(default)]
    servers: Vec<u64>,
}

/// Lets the chosen servers pull this model.
pub async fn deploy(
    Authenticated(user): Authenticated<User>,
    name: Name,
    Valid(form): Valid<Deploy>,
) -> laravel::Result<Redirect> {
    let model = model_ref(name)?;
    let servers = Server::find_many(form.servers).await?;
    if servers.is_empty() {
        invalid!(servers => "Choose at least one server.");
    }
    let mut failed = vec![];
    for server in &servers {
        match transfers::pull(&user, server, &model).await {
            Ok(_) => AuditLog::write("model.deployed", &model.short(), &server.name).await?,
            Err(error) => match error.downcast_ref::<RegistryError>() {
                Some(e) => failed.push(format!("{}: {e}", server.name)),
                None => return Err(error),
            },
        }
    }
    let to = redirect!(transfer_pages::index);
    Ok(match failed.as_slice() {
        [] => to.with("ok", format!("{} is on its way.", model.short())),
        _ => to.with("warn", failed.join(" ")),
    })
}

#[laravel::input]
#[validate(authenticated)]
pub struct CopyTo {
    #[validate(required)]
    project: String,
    #[validate(required)]
    model: String,
    #[validate(required)]
    tag: String,
}

pub async fn copy(
    Authenticated(user): Authenticated<User>,
    name: Name,
    Valid(form): Valid<CopyTo>,
) -> laravel::Result<Redirect> {
    let from = model_ref(name)?;
    let Some(to) = ModelRef::new(&form.project, &form.model, &form.tag) else {
        invalid!(model => "Use letters, digits, dots, dashes and underscores.");
    };
    registry::copy(&from, &to, &user.name).await?;
    AuditLog::write("model.copied", &from.short(), &to.short()).await?;
    let message = format!("{} is now also {}.", from.short(), to.short());
    Ok(redirect!(show, &to.project, &to.model, &to.tag).with("ok", message))
}

pub async fn destroy(name: Name) -> laravel::Result<Redirect> {
    let model = model_ref(name)?;
    registry::delete_tag(&model).await?;
    AuditLog::write("model.tag_deleted", &model.short(), "").await?;
    let message = format!("{} deleted. Its files are cleaned up after a day.", model.short());
    Ok(redirect!(catalog::index).with("ok", message))
}
