use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use modelkeeper_registry::access;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    /// Your own models.
    Hosted,
    /// A copy of another registry, filled by the pulls.
    Cache,
}

#[model(route_key = "name")]
pub struct Project {
    pub id: u64,
    pub name: String,
    pub description: Option<String>,
    pub kind: ProjectKind,
    #[default]
    pub public: bool,
    #[default]
    pub immutable_tags: bool,
    pub quota_gb: Option<u32>,
    pub upstream_url: Option<String>,
    pub upstream_namespace: Option<String>,
    #[default]
    pub refresh_minutes: u32,
    pub expire_days: Option<u32>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Project {
    pub fn is_cache(&self) -> bool {
        self.kind == ProjectKind::Cache
    }

    /// The same rule as in the form (http/handlers/projects.rs).
    pub fn valid_name(name: &str) -> bool {
        let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
        !name.is_empty() && name.len() <= 80 && !name.starts_with(['-', '_']) && name.chars().all(good)
    }

    /// The projects a model can be stored in by hand.
    pub async fn hosted_names() -> laravel::Result<Vec<String>> {
        Project::query()
            .filter(Project::kind.eq(ProjectKind::Hosted))
            .order_by(Project::name)
            .pluck(Project::name)
            .await
    }

    pub fn for_registry(&self) -> access::Project {
        let upstream = match (self.is_cache(), &self.upstream_url, &self.upstream_namespace) {
            (true, Some(url), Some(namespace)) => {
                Some(access::Upstream { url: url.clone(), namespace: namespace.clone() })
            }
            _ => None,
        };
        access::Project {
            name: self.name.clone(),
            public: self.public,
            immutable_tags: self.immutable_tags,
            quota_bytes: self.quota_gb.map(|gb| u64::from(gb) * 1_000_000_000),
            refresh_secs: u64::from(self.refresh_minutes) * 60,
            expire_days: self.expire_days.filter(|_| upstream.is_some()).map(u64::from),
            upstream,
        }
    }
}

#[factory(Project)]
pub struct ProjectFactory;

impl ProjectFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Project> {
        create!(Project { name: format!("project-{}", fake.unique().number(1..=1_000_000)), kind: ProjectKind::Hosted })
    }
}
