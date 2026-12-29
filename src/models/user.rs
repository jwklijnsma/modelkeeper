use laravel::auth::{Authenticatable, RememberToken, TwoFactorCredentials};
use laravel::crypt::Encrypted;
use laravel::hash::PasswordHash;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Each role includes the rights of the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Operator,
    Admin,
}

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: Option<PasswordHash>,
    pub role: Role,
    #[default]
    pub active: bool,
    #[serde(skip)]
    pub two_factor: Option<Encrypted<TwoFactorCredentials>>,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    /// The user's id at the single sign-on provider.
    #[serde(skip)]
    pub sso_id: Option<String>,
    pub last_login_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl User {
    /// Without this person nobody could manage users any more.
    pub async fn is_last_admin(&self) -> laravel::Result<bool> {
        if self.role != Role::Admin || !self.active {
            return Ok(false);
        }
        let others = User::query()
            .filter(User::role.eq(Role::Admin) & User::active.eq(true) & User::id.ne(self.id))
            .exists()
            .await?;
        Ok(!others)
    }
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            name: fake.name(),
            email: fake.unique().email(),
            password: "correct horse battery",
            role: Role::Admin,
        })
    }

    pub fn role(self, role: Role) -> Self {
        self.state(move |user, _| user.role(role))
    }
}
