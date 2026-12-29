use laravel::hash::Password;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use laravel::view::View;
use serde_json::json;

use crate::models::{AuditLog, Role, User};

pub async fn index() -> laravel::Result<View> {
    let users: Vec<_> = User::query()
        .order_by(User::name)
        .get()
        .await?
        .iter()
        .map(|u| json!({ "user": u, "two_factor": u.has_two_factor(), "sso": u.sso_id.is_some() && u.password.is_none() }))
        .collect();
    Ok(view("users.index", data! { users }))
}

pub async fn create() -> View {
    view("users.form", data! { user => None::<User>, two_factor => false })
}

#[laravel::input]
#[validate(authenticated)]
pub struct NewUser {
    #[validate(required, max_length(120))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(255), unique(User::email))]
    email: String,
    role: Role,
    #[validate(required, password(min = 12), confirmed)]
    password: Password,
}

pub async fn store(Valid(form): Valid<NewUser>) -> laravel::Result<Redirect> {
    let user = create!(User { name: form.name, email: form.email, role: form.role, password: &form.password }).await?;
    AuditLog::write("user.created", &user.email, &format!("{:?}", user.role).to_lowercase()).await?;
    Ok(redirect!(index).with("ok", format!("User {} created.", user.email)))
}

pub async fn edit(user: User) -> View {
    let two_factor = user.has_two_factor();
    view("users.form", data! { user, two_factor })
}

#[laravel::input]
#[validate(authenticated)]
pub struct EditUser {
    #[validate(required, max_length(120))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(255), unique(User::email, ignore = route))]
    email: String,
    role: Role,
    #[serde(default)]
    active: bool,
    #[validate(password(min = 12), confirmed)]
    password: Option<Password>,
}

pub async fn update(
    Authenticated(me): Authenticated<User>,
    mut user: User,
    Valid(form): Valid<EditUser>,
) -> laravel::Result<Redirect> {
    let loses_admin = form.role != Role::Admin || !form.active;
    if user.is(&me) && loses_admin {
        invalid!(role => "You cannot demote or disable your own account.");
    }
    if loses_admin && user.is_last_admin().await? {
        invalid!(role => "This is the last active administrator.");
    }
    update!(user { name: form.name, email: form.email, role: form.role, active: form.active }).await?;
    if let Some(password) = &form.password {
        // A new password also signs the user out everywhere...
        update!(user { password }).await?;
    }
    let what = if form.password.is_some() { "new password" } else { "" };
    AuditLog::write("user.updated", &user.email, what).await?;
    Ok(redirect!(index).with("ok", format!("User {} saved.", user.email)))
}

pub async fn reset_two_factor(mut user: User) -> laravel::Result<Redirect> {
    update!(user { two_factor: None }).await?;
    AuditLog::write("user.2fa_reset", &user.email, "").await?;
    Ok(redirect!(index).with("ok", format!("Two-factor authentication reset for {}.", user.email)))
}

pub async fn destroy(Authenticated(me): Authenticated<User>, user: User) -> laravel::Result<Redirect> {
    if user.is(&me) {
        return Ok(redirect!(index).with("warn", "You cannot delete your own account."));
    }
    if user.is_last_admin().await? {
        return Ok(redirect!(index).with("warn", "This is the last active administrator."));
    }
    let email = user.email.clone();
    user.delete().await?;
    AuditLog::write("user.deleted", &email, "").await?;
    Ok(redirect!(index).with("ok", format!("User {email} deleted.")))
}
