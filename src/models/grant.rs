use std::collections::{BTreeMap, HashMap};

use laravel::model::{BelongsTo, create, model, update};
use modelkeeper_registry::access::Right;

use crate::models::{Client, Project};

/// What a client may do in a project: `pull`, or `push`, which includes pulling.
#[model]
pub struct Grant {
    pub id: u64,
    pub client_id: u64,
    pub project_id: u64,
    pub access: String,

    #[belongs_to]
    pub client: BelongsTo<Client>,
    #[belongs_to]
    pub project: BelongsTo<Project>,
}

/// The `access[<id>]` selects of a form: nothing, `pull` or `push` for every row.
pub type AccessForm = HashMap<String, Option<String>>;

impl Grant {
    pub fn right(&self) -> Right {
        if self.access == "push" { Right::Push } else { Right::Pull }
    }

    /// Replaces everything one client may do.
    pub async fn replace_for_client(client: &Client, form: &AccessForm) -> laravel::Result<()> {
        Grant::query().filter(Grant::client_id.eq(client.id)).delete().await?;
        for project in Project::all().await? {
            if let Some(access) = chosen(form, project.id, &project) {
                create!(Grant { client_id: client.id, project_id: project.id, access }).await?;
            }
        }
        Ok(())
    }

    /// Replaces everything clients may do in one project.
    pub async fn replace_for_project(project: &Project, form: &AccessForm) -> laravel::Result<()> {
        Grant::query().filter(Grant::project_id.eq(project.id)).delete().await?;
        for client in Client::all().await? {
            if let Some(access) = chosen(form, client.id, project) {
                create!(Grant { client_id: client.id, project_id: project.id, access }).await?;
            }
        }
        Ok(())
    }

    /// Gives a client this access, unless it has it already. True when something changed.
    pub async fn add(client: &Client, project: &Project, access: &str) -> laravel::Result<bool> {
        let access = if project.is_cache() { "pull" } else { access };
        let old =
            Grant::query().filter(Grant::client_id.eq(client.id) & Grant::project_id.eq(project.id)).first().await?;
        match old {
            Some(old) if old.access == access || old.access == "push" => return Ok(false),
            Some(mut old) => update!(old { access }).await?,
            None => {
                create!(Grant { client_id: client.id, project_id: project.id, access }).await?;
            }
        }
        Ok(true)
    }

    /// For the form: row id to `pull` or `push`.
    pub fn by_row(grants: &[Grant], row: impl Fn(&Grant) -> u64) -> BTreeMap<String, String> {
        grants.iter().map(|g| (row(g).to_string(), g.access.clone())).collect()
    }
}

/// The choice in one row. Nobody pushes to a cache.
fn chosen(form: &AccessForm, row: u64, project: &Project) -> Option<&'static str> {
    match form.get(&row.to_string())?.as_deref()? {
        "push" if !project.is_cache() => Some("push"),
        "push" | "pull" => Some("pull"),
        _ => None,
    }
}
